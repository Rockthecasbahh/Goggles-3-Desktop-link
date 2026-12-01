/*
 * goggles_splash_proxy — tiny static aarch64 loopback proxy for DJI Goggles 3.
 *
 * Listens on 127.0.0.1:42421 (forwarded from PC via `adb forward tcp:42420 tcp:42421`)
 * and forwards live Eyepiece frames bidirectionally to eyepiece_bridge on 127.0.0.1:42420.
 *
 * When the PC connection drops:
 *  - If USB-C cable is still connected (UDC/android_usb state == configured):
 *      plays animated 20 fps /data/local/tmp/reconnecting.h264 (orange easy-ease loader).
 *  - If USB-C cable is physically unplugged:
 *      shows /data/local/tmp/disconnected.h264 (red USB-C Disconnected screen).
 *  - Dynamically switches from Disconnected -> Reconnecting the instant USB-C is
 *    plugged back in, and hands control seamlessly back to live video when the PC connects.
 *  - Long-holding Back on the goggles exits cleanly back to the DJI menu.
 */

#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define LISTEN_PORT 42421
#define BRIDGE_PORT 42420
#define RECONNECT_PATH "/data/local/tmp/reconnecting.h264"
#define DISCONNECT_PATH "/data/local/tmp/disconnected.h264"
#define MAX_FRAMES 128

typedef struct {
    const uint8_t *ptr;
    size_t len;
} AuSlice;

typedef struct {
    uint8_t *raw;
    size_t raw_len;
    AuSlice frames[MAX_FRAMES];
    size_t count;
} H264Clip;

static uint64_t now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000ULL + (uint64_t)ts.tv_nsec / 1000ULL;
}

static int write_all(int fd, const uint8_t *buf, size_t len) {
    while (len > 0) {
        ssize_t n = send(fd, buf, len, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (n == 0) return -1;
        buf += (size_t)n;
        len -= (size_t)n;
    }
    return 0;
}

static int connect_bridge(void) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons(BRIDGE_PORT);
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);

    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static int is_aud_at(const uint8_t *buf, size_t len, size_t i) {
    return (i + 5 <= len) &&
           buf[i] == 0x00 && buf[i + 1] == 0x00 &&
           buf[i + 2] == 0x00 && buf[i + 3] == 0x01 &&
           (buf[i + 4] & 0x1f) == 0x09;
}

static void load_clip(const char *path, H264Clip *clip) {
    memset(clip, 0, sizeof(*clip));
    int fd = open(path, O_RDONLY);
    if (fd < 0) return;
    struct stat st;
    if (fstat(fd, &st) < 0 || st.st_size <= 0 || st.st_size > (8 << 20)) {
        close(fd);
        return;
    }
    size_t sz = (size_t)st.st_size;
    uint8_t *buf = (uint8_t *)malloc(sz);
    if (!buf) {
        close(fd);
        return;
    }
    size_t got = 0;
    while (got < sz) {
        ssize_t n = read(fd, buf + got, sz - got);
        if (n <= 0) {
            free(buf);
            close(fd);
            return;
        }
        got += (size_t)n;
    }
    close(fd);

    clip->raw = buf;
    clip->raw_len = sz;

    /* Split Annex-B stream on AUD (00 00 00 01 09) boundaries */
    size_t starts[MAX_FRAMES];
    size_t nstarts = 0;
    for (size_t i = 0; i + 5 <= sz && nstarts < MAX_FRAMES; i++) {
        if (is_aud_at(buf, sz, i)) {
            starts[nstarts++] = i;
        }
    }
    if (nstarts == 0) {
        clip->frames[0].ptr = buf;
        clip->frames[0].len = sz;
        clip->count = 1;
    } else {
        for (size_t k = 0; k < nstarts; k++) {
            size_t s = starts[k];
            size_t e = (k + 1 < nstarts) ? starts[k + 1] : sz;
            clip->frames[k].ptr = buf + s;
            clip->frames[k].len = e - s;
        }
        clip->count = nstarts;
    }
}

/* Read a short sysfs text line into buf. Returns 1 on success. */
static int read_sysfs_line(const char *path, char *buf, size_t cap) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) return 0;
    ssize_t n = read(fd, buf, cap - 1);
    close(fd);
    if (n <= 0) return 0;
    buf[n] = '\0';
    while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r' || buf[n - 1] == ' ')) {
        buf[--n] = '\0';
    }
    return 1;
}

/* Return 1 if USB-C cable is currently connected to a host PC, 0 if unplugged. */
static int is_usb_connected(void) {
    char val[64];
    int saw_any = 0;

    DIR *d = opendir("/sys/class/udc");
    if (d) {
        struct dirent *ent;
        while ((ent = readdir(d)) != NULL) {
            if (ent->d_name[0] == '.') continue;
            char path[256];
            snprintf(path, sizeof(path), "/sys/class/udc/%s/state", ent->d_name);
            if (read_sysfs_line(path, val, sizeof(val))) {
                saw_any = 1;
                if (strcasecmp(val, "configured") == 0) {
                    closedir(d);
                    return 1;
                }
            }
        }
        closedir(d);
    }

    if (read_sysfs_line("/sys/class/android_usb/android0/state", val, sizeof(val))) {
        saw_any = 1;
        if (strcasecmp(val, "CONFIGURED") == 0) {
            return 1;
        }
    }

    /* If we could read UDC/android_usb and none reported configured -> unplugged */
    return saw_any ? 0 : 0;
}

static void put_le16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)(v & 0xff);
    p[1] = (uint8_t)((v >> 8) & 0xff);
}
static void put_le32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xff);
    p[1] = (uint8_t)((v >> 8) & 0xff);
    p[2] = (uint8_t)((v >> 16) & 0xff);
    p[3] = (uint8_t)((v >> 24) & 0xff);
}
static void put_le64(uint8_t *p, uint64_t v) {
    put_le32(p, (uint32_t)(v & 0xffffffffULL));
    put_le32(p + 4, (uint32_t)(v >> 32));
}

static int send_ep_stream(int fd, uint16_t w, uint16_t h, uint8_t fps) {
    uint8_t msg[16];
    msg[0] = 'E'; msg[1] = 'P';
    msg[2] = 0x04; /* EP_STREAM */
    msg[3] = 0x00;
    put_le32(msg + 4, 8);
    put_le16(msg + 8, w);
    put_le16(msg + 10, h);
    msg[12] = 0; /* H264 */
    msg[13] = fps;
    msg[14] = 0; msg[15] = 0;
    return write_all(fd, msg, sizeof(msg));
}

static int send_ep_video(int fd, const uint8_t *au, size_t au_len, uint64_t pts_us, int key) {
    uint8_t hdr[20];
    hdr[0] = 'E'; hdr[1] = 'P';
    hdr[2] = 0x01; /* EP_VIDEO */
    hdr[3] = key ? 0x01 : 0x00;
    put_le32(hdr + 4, (uint32_t)(12 + au_len));
    put_le64(hdr + 8, pts_us);
    hdr[16] = 0; /* H264 */
    hdr[17] = 0; hdr[18] = 0; hdr[19] = 0;
    if (write_all(fd, hdr, sizeof(hdr)) < 0) return -1;
    return write_all(fd, au, au_len);
}

/* Relay client_fd <-> bridge_fd. Returns 1 if client closed first (show splash),
 * or 0 if bridge closed first (user exited via goggles Back button). */
static int relay_session(int client_fd, int bridge_fd) {
    static uint8_t buf[65536];
    struct pollfd pfds[2];
    pfds[0].fd = client_fd;
    pfds[0].events = POLLIN;
    pfds[1].fd = bridge_fd;
    pfds[1].events = POLLIN;

    for (;;) {
        int r = poll(pfds, 2, -1);
        if (r < 0) {
            if (errno == EINTR) continue;
            return 0;
        }
        if (pfds[1].revents & (POLLIN | POLLHUP | POLLERR)) {
            ssize_t n = read(bridge_fd, buf, sizeof(buf));
            if (n <= 0) return 0;
            if (write_all(client_fd, buf, (size_t)n) < 0) return 1;
        }
        if (pfds[0].revents & (POLLIN | POLLHUP | POLLERR)) {
            ssize_t n = read(client_fd, buf, sizeof(buf));
            if (n <= 0) return 1;
            if (write_all(bridge_fd, buf, (size_t)n) < 0) return 0;
        }
    }
}

/* Play Reconnecting (animated, 20 fps) when USB cable is connected, or
 * Disconnected (red) when USB cable is unplugged, switching dynamically. */
static void run_idle_splash(int listen_fd, const H264Clip *reconn, const H264Clip *disconn) {
    if (reconn->count == 0 && disconn->count == 0) return;

    usleep(180000);
    struct pollfd chk = { .fd = listen_fd, .events = POLLIN };
    if (poll(&chk, 1, 0) > 0) return;

    int sfd = connect_bridge();
    if (sfd < 0) return;

    if (send_ep_stream(sfd, 1920, 1080, 20) < 0) {
        close(sfd);
        return;
    }

    uint64_t t0 = now_us();
    uint64_t next_frame = t0;
    uint64_t next_usb_chk = 0;
    int usb_up = is_usb_connected();
    size_t fidx = 0;
    uint8_t drain[4096];

    for (;;) {
        uint64_t now = now_us();
        if (now >= next_usb_chk) {
            int cur_usb = is_usb_connected();
            if (cur_usb != usb_up) {
                usb_up = cur_usb;
                fidx = 0; /* restart at IDR when switching splash state */
            }
            next_usb_chk = now + 250000ULL; /* check USB state 4x/sec */
        }

        if (now >= next_frame) {
            const H264Clip *clip = (usb_up && reconn->count > 0)
                ? reconn
                : (disconn->count > 0 ? disconn : reconn);
            if (fidx >= clip->count) fidx = 0;
            const AuSlice *au = &clip->frames[fidx];
            int key = (fidx == 0);
            if (send_ep_video(sfd, au->ptr, au->len, now - t0, key) < 0) {
                break;
            }
            fidx = (fidx + 1) % clip->count;
            /* 20 fps (50ms) for animated Reconnecting, 10 fps (100ms) for static Disconnected */
            next_frame = now + (clip->count > 1 ? 50000ULL : 100000ULL);
        }

        uint64_t now2 = now_us();
        int wait_ms = (next_frame > now2) ? (int)((next_frame - now2) / 1000ULL) : 1;
        if (wait_ms < 1) wait_ms = 1;
        if (wait_ms > 50) wait_ms = 50;

        struct pollfd pfds[2];
        pfds[0].fd = listen_fd;
        pfds[0].events = POLLIN;
        pfds[1].fd = sfd;
        pfds[1].events = POLLIN;
        int r = poll(pfds, 2, wait_ms);
        if (r < 0 && errno != EINTR) break;
        if (r > 0) {
            if (pfds[0].revents & POLLIN) break;
            if (pfds[1].revents & (POLLIN | POLLHUP | POLLERR)) {
                ssize_t n = read(sfd, drain, sizeof(drain));
                if (n <= 0) break; /* user long-held Back on goggles */
            }
        }
    }
    close(sfd);
    usleep(120000);
}

int main(void) {
    signal(SIGPIPE, SIG_IGN);

    H264Clip reconn, disconn;
    load_clip(RECONNECT_PATH, &reconn);
    load_clip(DISCONNECT_PATH, &disconn);

    int lfd = socket(AF_INET, SOCK_STREAM, 0);
    if (lfd < 0) return 1;
    int one = 1;
    setsockopt(lfd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons(LISTEN_PORT);
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);

    if (bind(lfd, (struct sockaddr *)&addr, sizeof(addr)) < 0) return 2;
    if (listen(lfd, 4) < 0) return 3;

    for (;;) {
        int cfd = accept(lfd, NULL, NULL);
        if (cfd < 0) {
            if (errno == EINTR) continue;
            usleep(100000);
            continue;
        }
        setsockopt(cfd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));

        int bfd = connect_bridge();
        if (bfd < 0) {
            close(cfd);
            continue;
        }

        int show_splash = relay_session(cfd, bfd);
        close(cfd);
        close(bfd);

        if (show_splash) {
            run_idle_splash(lfd, &reconn, &disconn);
        }
    }
    return 0;
}
