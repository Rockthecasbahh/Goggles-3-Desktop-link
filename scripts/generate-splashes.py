#!/usr/bin/env python3
"""Generate 1920x1080 glassmorphic Connecting (animated easy-ease, orange),
Reconnecting (animated easy-ease, orange), and Disconnected (red) splash
screens encoded as VC8000D-compatible H.264 Annex-B streams with AUDs."""

import math
import os
import shutil
import subprocess
import tempfile
from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BG_DIR = os.path.join(ROOT, "packaging", "backgrounds")
FONT_DIR = os.path.join(ROOT, "packaging", "fonts")
OUT_DIR = os.path.join(ROOT, "packaging", "splash")
os.makedirs(OUT_DIR, exist_ok=True)

W, H = 1920, 1080
FPS = 20
ANIM_FRAMES = 40  # 2.0-second seamless easy-ease loop at 20 fps


def load_font(name: str, size: int) -> ImageFont.FreeTypeFont:
    return ImageFont.truetype(os.path.join(FONT_DIR, name), size)


def ease_in_out_cubic(t: float) -> float:
    """Classic 'Easy Ease' (cubic-bezier 0.42, 0, 0.58, 1 approximation)."""
    if t < 0.5:
        return 4.0 * t * t * t
    return 1.0 - math.pow(-2.0 * t + 2.0, 3) / 2.0


def build_base_card(
    bg_file: str,
    accent_rgb: tuple[int, int, int],
    badge_text: str,
    headline: str,
    subtitle: str,
    footer_hint: str,
    credit: str,
    has_loader: bool,
) -> tuple[Image.Image, tuple[int, int, int, int]]:
    bg = Image.open(os.path.join(BG_DIR, bg_file)).convert("RGBA")
    bg = bg.resize((W, H), Image.Resampling.LANCZOS)

    scrim = Image.new("RGBA", (W, H), (8, 12, 18, 95))
    canvas = Image.alpha_composite(bg, scrim)

    card_w, card_h = 880, 440 if has_loader else 420
    cx, cy = (W - card_w) // 2, (H - card_h) // 2
    card_box = (cx, cy, cx + card_w, cy + card_h)

    blurred = canvas.crop(card_box).filter(ImageFilter.GaussianBlur(radius=22))
    glass_tint = Image.new("RGBA", (card_w, card_h), (24, 28, 36, 182))
    frosted = Image.alpha_composite(blurred, glass_tint)

    mask = Image.new("L", (card_w, card_h), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, card_w - 1, card_h - 1), radius=18, fill=255)
    canvas.paste(frosted, (cx, cy), mask)

    draw = ImageDraw.Draw(canvas)
    draw.rounded_rectangle(card_box, radius=18, outline=(255, 255, 255, 88), width=2)
    draw.rounded_rectangle(
        (cx + 36, cy + 30, cx + card_w - 36, cy + 34),
        radius=2,
        fill=(*accent_rgb, 240),
    )

    f_brand = load_font("DIN-Bold.ttf", 64)
    f_badge = load_font("DIN-Bold.ttf", 26)
    f_head = load_font("DIN-Medium.ttf", 40)
    f_sub = load_font("DIN-Regular.ttf", 27)
    f_hint = load_font("DIN-Regular.ttf", 22)
    f_credit = load_font("DIN-Regular.ttf", 20)

    brand_text = "GOGGLES LINK"
    bw = draw.textlength(brand_text, font=f_brand)
    draw.text(((W - bw) / 2, cy + 56), brand_text, font=f_brand, fill=(248, 250, 252, 255))

    pill_w = int(draw.textlength(badge_text, font=f_badge)) + 64
    pill_h = 48
    px = (W - pill_w) // 2
    py = cy + 142
    draw.rounded_rectangle((px, py, px + pill_w, py + pill_h), radius=8, fill=(*accent_rgb, 235))
    draw.rounded_rectangle(
        (px + 12, py + 11, px + 18, py + pill_h - 11),
        radius=3,
        fill=(255, 255, 255, 245),
    )
    draw.text((px + 32, py + 8), badge_text, font=f_badge, fill=(255, 255, 255, 255))

    hw = draw.textlength(headline, font=f_head)
    draw.text(((W - hw) / 2, cy + 214), headline, font=f_head, fill=(245, 247, 250, 255))

    sw = draw.textlength(subtitle, font=f_sub)
    draw.text(((W - sw) / 2, cy + 272), subtitle, font=f_sub, fill=(200, 208, 218, 240))

    # Recessed loader bar track coordinates
    bar_w, bar_h = 520, 10
    bx = (W - bar_w) // 2
    by = cy + 332
    if has_loader:
        draw.rounded_rectangle(
            (bx, by, bx + bar_w, by + bar_h),
            radius=5,
            fill=(255, 255, 255, 38),
        )

    hint_y = cy + 372 if has_loader else cy + 350
    fw = draw.textlength(footer_hint, font=f_hint)
    draw.text(((W - fw) / 2, hint_y), footer_hint, font=f_hint, fill=(155, 165, 178, 225))

    cw = draw.textlength(credit, font=f_credit)
    draw.text((W - cw - 28 + 1, H - 38 + 1), credit, font=f_credit, fill=(0, 0, 0, 190))
    draw.text((W - cw - 28, H - 38), credit, font=f_credit, fill=(255, 255, 255, 200))

    return canvas, (bx, by, bar_w, bar_h)


def render_animated_splash(
    bg_file: str,
    accent_rgb: tuple[int, int, int],
    badge_text: str,
    headline: str,
    subtitle: str,
    footer_hint: str,
    credit: str,
    out_h264: str,
    preview_png: str | None = None,
) -> None:
    base, (bx, by, bar_w, bar_h) = build_base_card(
        bg_file, accent_rgb, badge_text, headline, subtitle, footer_hint, credit, has_loader=True
    )

    tmp = tempfile.mkdtemp(prefix="goggles-anim-")
    try:
        for i in range(ANIM_FRAMES):
            # Ping-pong seamless easy-ease motion across the bar (0 -> 1 -> 0)
            phase = i / float(ANIM_FRAMES)
            if phase < 0.5:
                u = ease_in_out_cubic(phase * 2.0)
            else:
                u = ease_in_out_cubic((1.0 - phase) * 2.0)

            # Pill width breathes subtly at the middle of travel for a smooth fluid feel
            seg_w = int(130 + 70 * math.sin(phase * 2.0 * math.pi) ** 2)
            x0 = bx + int(u * (bar_w - seg_w))
            x1 = x0 + seg_w

            frame = base.copy()
            d = ImageDraw.Draw(frame)
            d.rounded_rectangle((x0, by, x1, by + bar_h), radius=5, fill=(*accent_rgb, 255))
            # Subtle bright highlight core
            d.rounded_rectangle(
                (x0 + 8, by + 2, x1 - 8, by + bar_h - 2),
                radius=3,
                fill=(255, 232, 190, 210),
            )
            rgb = frame.convert("RGB")
            rgb.save(os.path.join(tmp, f"f_{i:03d}.png"), "PNG")
            if preview_png and i == 10:
                rgb.save(preview_png, "PNG")

        subprocess.run(
            [
                "ffmpeg",
                "-y",
                "-loglevel",
                "error",
                "-framerate",
                str(FPS),
                "-i",
                os.path.join(tmp, "f_%03d.png"),
                "-vf",
                "format=yuv420p",
                "-c:v",
                "libx264",
                "-preset",
                "slow",
                "-crf",
                "22",
                "-profile:v",
                "high",
                "-level:v",
                "5.1",
                "-x264-params",
                f"aud=1:keyint={ANIM_FRAMES}:min-keyint={ANIM_FRAMES}:scenecut=0:ref=1:bframes=0:repeat-headers=1",
                "-f",
                "h264",
                out_h264,
            ],
            check=True,
        )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    size_kb = os.path.getsize(out_h264) / 1024.0
    print(f"Generated animated {out_h264} ({ANIM_FRAMES} frames @ {FPS} fps, {size_kb:.1f} KB)")


def render_static_splash(
    bg_file: str,
    accent_rgb: tuple[int, int, int],
    badge_text: str,
    headline: str,
    subtitle: str,
    footer_hint: str,
    credit: str,
    out_h264: str,
    out_png: str,
) -> None:
    canvas, _ = build_base_card(
        bg_file, accent_rgb, badge_text, headline, subtitle, footer_hint, credit, has_loader=False
    )
    canvas.convert("RGB").save(out_png, "PNG")
    subprocess.run(
        [
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-loop",
            "1",
            "-i",
            out_png,
            "-frames:v",
            "1",
            "-vf",
            "format=yuv420p",
            "-c:v",
            "libx264",
            "-preset",
            "slow",
            "-crf",
            "20",
            "-profile:v",
            "high",
            "-level:v",
            "5.1",
            "-x264-params",
            "aud=1:keyint=1:min-keyint=1:scenecut=0:ref=1:bframes=0:repeat-headers=1",
            "-f",
            "h264",
            out_h264,
        ],
        check=True,
    )
    size_kb = os.path.getsize(out_h264) / 1024.0
    print(f"Generated static {out_h264} ({size_kb:.1f} KB)")


if __name__ == "__main__":
    ORANGE = (245, 124, 0)  # Vibrant aviation orange
    RED = (235, 68, 54)

    render_animated_splash(
        bg_file="bg1_surf.jpg",
        accent_rgb=ORANGE,
        badge_text="CONNECTING",
        headline="Establishing Desktop Video Link...",
        subtitle="Initializing screen capture and H.264 encoder on PC",
        footer_hint="Hold Back on goggles at any time to return to menu",
        credit="Photo by Kiril Dobrev · Pixabay",
        out_h264=os.path.join(OUT_DIR, "connecting.h264"),
        preview_png=os.path.join(OUT_DIR, "connecting.png"),
    )
    render_animated_splash(
        bg_file="bg2_island.jpg",
        accent_rgb=ORANGE,
        badge_text="RECONNECTING",
        headline="Reconnecting to PC...",
        subtitle="USB-C link detected — waiting for Goggles Link stream",
        footer_hint="Hold Back on goggles to exit to DJI menu",
        credit="Photo by Roberto Lee Cortes (Lenzatic) · Pixabay",
        out_h264=os.path.join(OUT_DIR, "reconnecting.h264"),
        preview_png=os.path.join(OUT_DIR, "reconnecting.png"),
    )
    render_static_splash(
        bg_file="bg4_autumn.jpg",
        accent_rgb=RED,
        badge_text="DISCONNECTED",
        headline="USB-C Cable Disconnected",
        subtitle="Plug USB-C back into PC — Goggles Link will reconnect automatically",
        footer_hint="Hold Back on goggles to exit to DJI menu",
        credit="Photo by Yunuscan Zeybek · Pixabay",
        out_h264=os.path.join(OUT_DIR, "disconnected.h264"),
        out_png=os.path.join(OUT_DIR, "disconnected.png"),
    )
