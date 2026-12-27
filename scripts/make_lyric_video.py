import math
import os
import subprocess
import sys

import imageio_ffmpeg
import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont
from scipy.io import wavfile

# Semua path relatif terhadap akar repo. Audio dan hasil bisa diganti:
#   python scripts/make_lyric_video.py [audio.wav] [hasil.mp4]
REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
AUDIO_PATH = sys.argv[1] if len(sys.argv) > 1 else os.path.join(REPO, "lofi_vocal_refsync_74_5bpm.wav")
LOGO_PATH = os.path.join(REPO, "assets", "icon.png")
BLENDER_LOOP_PATH = os.path.join(REPO, "assets", "blender_bg_loop.mp4")
OUTPUT_PATH = sys.argv[2] if len(sys.argv) > 2 else os.path.join(REPO, "patah_hati_neon_lyric_video.mp4")

W, H = 1280, 720
FPS = 24
BPM = 74.56
BAR = 4.0 * 60.0 / BPM  # 3.2189s
T0 = 0.180

# (start_sec, end_sec, section_label, lyric_text)
LYRICS = [
    # Verse 1 (Bar 8-15)
    (T0 + 8 * BAR, T0 + 10 * BAR, "VERSE 1", "Lampu jalan berdarah di aspal basah"),
    (T0 + 10 * BAR, T0 + 12 * BAR, "VERSE 1", "Jumat malam lagi, lagi-lagi salah arah"),
    (T0 + 12 * BAR, T0 + 14 * BAR, "VERSE 1", "Ponselku dingin di tangan yang gemetar"),
    (T0 + 14 * BAR, T0 + 16 * BAR, "VERSE 1", "Janji yang diam di kota yang pecah"),
    # Prechorus 1 (Bar 16-19)
    (T0 + 16 * BAR, T0 + 18 * BAR, "PRE-CHORUS", "Bayang-bayang menari, memanggil namamu"),
    (T0 + 18 * BAR, T0 + 20 * BAR, "PRE-CHORUS", "Menyulut lagi api yang dulu membisu"),
    # Chorus 1 (Bar 20-31)
    (T0 + 20 * BAR, T0 + 22 * BAR, "CHORUS", "Oh, patah hatiku yang neon"),
    (T0 + 22 * BAR, T0 + 24 * BAR, "CHORUS", "Rasa getir berkilau, ya ampun"),
    (T0 + 24 * BAR, T0 + 26 * BAR, "CHORUS", "Kota ini bersenandung nada pilu"),
    (T0 + 26 * BAR, T0 + 28 * BAR, "CHORUS", "Di bawah bulan buatan itu"),
    (T0 + 28 * BAR, T0 + 30 * BAR, "CHORUS", "Patah hati neon, bersinarlah"),
    (T0 + 30 * BAR, T0 + 32 * BAR, "CHORUS", "Lewat malam yang sepi entah sampai kapan"),
    # Solo Break (Bar 32-35)
    (T0 + 32 * BAR, T0 + 36 * BAR, "SOLO BREAK", "♪  Instrumental Break  ♪"),
    # Verse 2 (Bar 36-43)
    (T0 + 36 * BAR, T0 + 38 * BAR, "VERSE 2", "Kususuri hantu dirimu di embun kaca"),
    (T0 + 38 * BAR, T0 + 40 * BAR, "VERSE 2", "Momen-momen selamanya cepat sirna, percuma"),
    (T0 + 40 * BAR, T0 + 42 * BAR, "VERSE 2", "Tiap sirene meraung bawa ingatan"),
    (T0 + 42 * BAR, T0 + 44 * BAR, "VERSE 2", "Tentang kita dulu, dan yang tak pernah jadi kenyataan"),
    # Prechorus 2 (Bar 44-47)
    (T0 + 44 * BAR, T0 + 46 * BAR, "PRE-CHORUS", "Pikiranku seperti ngengat ke cahaya yang berbahaya"),
    (T0 + 46 * BAR, T0 + 48 * BAR, "PRE-CHORUS", "Makin terang di malam yang kian patah"),
    # Chorus 2 (Bar 48-56 -> ~25.75s total, ~4.29s per line)
    (154.69, 159.10, "CHORUS", "Oh, patah hatiku yang neon"),
    (159.10, 163.50, "CHORUS", "Rasa getir berkilau, ya ampun"),
    (163.50, 167.80, "CHORUS", "Kota ini bersenandung nada pilu"),
    (167.80, 172.00, "CHORUS", "Di bawah bulan buatan itu"),
    (172.00, 176.25, "CHORUS", "Patah hati neon, bersinarlah"),
    (176.25, 181.20, "CHORUS", "Lewat malam yang sepi entah sampai kapan"),
]


def load_font(candidates, size):
    for p in candidates:
        if os.path.exists(p):
            return ImageFont.truetype(p, size)
    return ImageFont.load_default()


FONT_DIR = r"C:\Windows\Fonts"
FONT_BOLD = load_font([os.path.join(FONT_DIR, f) for f in ("segoeuib.ttf", "arialbd.ttf", "calibrib.ttf")], 48)
FONT_TITLE = load_font([os.path.join(FONT_DIR, f) for f in ("segoeuib.ttf", "arialbd.ttf")], 68)
FONT_CTX = load_font([os.path.join(FONT_DIR, f) for f in ("segoeui.ttf", "arial.ttf")], 28)
FONT_SMALL = load_font([os.path.join(FONT_DIR, f) for f in ("segoeuib.ttf", "arialbd.ttf")], 18)
FONT_TINY = load_font([os.path.join(FONT_DIR, f) for f in ("segoeui.ttf", "arial.ttf")], 16)


def safe_rounded_rect(draw, box, radius, fill):
    """rounded_rectangle yang aman untuk kotak sangat kecil (bug di sebagian versi Pillow)."""
    x0, y0, x1, y1 = (int(round(v)) for v in box)
    rad = min(radius, (x1 - x0 - 2) // 2, (y1 - y0 - 2) // 2)
    if rad <= 0:
        draw.rectangle([x0, y0, x1, y1], fill=fill)
    else:
        draw.rounded_rectangle([x0, y0, x1, y1], radius=rad, fill=fill)


def compute_audio_features(audio_path, fps, n_bars=48):
    sr, data = wavfile.read(audio_path)
    mono = data.mean(axis=1).astype(np.float32) if data.ndim > 1 else data.astype(np.float32)
    if data.dtype == np.int16:
        mono /= 32768.0
    elif data.dtype == np.int32:
        mono /= 2147483648.0
    duration = len(mono) / sr
    n_frames = int(math.ceil(duration * fps))
    hop = sr / fps
    win = 2048
    hann = np.hanning(win).astype(np.float32)

    # Logarithmic frequency bins from 45 Hz to 9000 Hz
    freqs = np.fft.rfftfreq(win, 1.0 / sr)
    edges = np.geomspace(45.0, 9000.0, n_bars + 1)
    bin_masks = []
    for i in range(n_bars):
        idx = np.where((freqs >= edges[i]) & (freqs < edges[i + 1]))[0]
        if len(idx) == 0:
            idx = np.array([int(np.argmin(np.abs(freqs - edges[i])))])
        bin_masks.append(idx)

    bars = np.zeros((n_frames, n_bars), dtype=np.float32)
    bass_env = np.zeros(n_frames, dtype=np.float32)

    padded = np.pad(mono, (win // 2, win))
    for f in range(n_frames):
        c = int(f * hop)
        seg = padded[c : c + win] * hann
        spec = np.abs(np.fft.rfft(seg))
        for b, idx in enumerate(bin_masks):
            bars[f, b] = np.mean(spec[idx])
        bass_env[f] = np.mean(spec[1:8])

    # Normalize & smooth temporally
    scale = np.percentile(bars, 99.0) + 1e-6
    bars = np.clip(bars / scale, 0.0, 1.0) ** 0.72
    bass_env = np.clip(bass_env / (np.percentile(bass_env, 98.5) + 1e-6), 0.0, 1.0)

    smooth = np.zeros_like(bars)
    prev = np.zeros(n_bars, dtype=np.float32)
    for f in range(n_frames):
        up = bars[f] > prev
        prev = np.where(up, prev * 0.35 + bars[f] * 0.65, prev * 0.80 + bars[f] * 0.20)
        smooth[f] = prev

    return duration, n_frames, smooth, bass_env


def make_base_background():
    """Pre-render moody midnight gradient + distant city bokeh + artificial moon."""
    y = np.linspace(0.0, 1.0, H, dtype=np.float32)[:, None]
    x = np.linspace(0.0, 1.0, W, dtype=np.float32)[None, :]

    # Dark indigo-to-plum-to-wet-asphalt gradient
    # sin(pi) di float32 sedikit negatif, jadi di-clip dulu agar tidak NaN
    s = np.clip(np.sin(y * math.pi), 0.0, 1.0)
    r = 10 + 26 * (s ** 1.6) * (0.65 + 0.35 * np.cos((x - 0.3) * 3.14))
    g = 12 + 10 * (1.0 - y) + 14 * np.exp(-((x - 0.78) ** 2 + (y - 0.28) ** 2) / 0.09)
    b = 26 + 38 * (1.0 - y * 0.65) + 22 * np.exp(-((x - 0.22) ** 2 + (y - 0.32) ** 2) / 0.11)

    rgb = np.stack([r, g, b], axis=-1).clip(0, 255).astype(np.uint8)
    bg = Image.fromarray(rgb, mode="RGB").convert("RGBA")

    overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    od = ImageDraw.Draw(overlay)

    # Subtle bokeh streetlights in the distance
    rng = np.random.default_rng(42)
    bokeh_colors = [
        (255, 70, 155),   # neon pink
        (65, 220, 255),   # cyan
        (180, 95, 255),   # purple
        (255, 175, 95),   # amber streetlight
    ]
    for _ in range(26):
        bx = int(rng.uniform(40, W - 40))
        by = int(rng.uniform(H * 0.56, H * 0.86))
        br = int(rng.uniform(14, 48))
        col = bokeh_colors[int(rng.integers(0, len(bokeh_colors)))]
        alpha = int(rng.uniform(18, 42))
        od.ellipse([bx - br, by - br, bx + br, by + br], fill=(*col, alpha))

    # "Artificial moon" in top-right sky
    mx, my, mr = int(W * 0.78), int(H * 0.24), 58
    od.ellipse([mx - mr * 2, my - mr * 2, mx + mr * 2, my + mr * 2], fill=(210, 185, 255, 36))
    od.ellipse([mx - mr, my - mr, mx + mr, my + mr], fill=(235, 226, 255, 95))

    overlay = overlay.filter(ImageFilter.GaussianBlur(radius=14))
    bg = Image.alpha_composite(bg, overlay)

    # Crisp subtle artificial moon halo
    moon_core = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    md = ImageDraw.Draw(moon_core)
    md.ellipse([mx - 42, my - 42, mx + 42, my + 42], fill=(242, 236, 255, 65))
    moon_core = moon_core.filter(ImageFilter.GaussianBlur(radius=3))
    bg = Image.alpha_composite(bg, moon_core)

    # Dark horizon vignette / wet road reflection strip
    vign = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    vd = ImageDraw.Draw(vign)
    for yy in range(int(H * 0.76), H):
        t = (yy - H * 0.76) / (H * 0.24)
        vd.line([(0, yy), (W, yy)], fill=(6, 8, 16, int(t * 175)))
    bg = Image.alpha_composite(bg, vign)

    # Load Rooty Loops icon watermark
    bg = Image.alpha_composite(bg, make_watermark_overlay())

    return bg.convert("RGB")


def wrap_text(draw, text, font, max_w):
    words = text.split()
    lines = []
    cur = ""
    for w in words:
        test = f"{cur} {w}".strip()
        if draw.textlength(test, font=font) <= max_w or not cur:
            cur = test
        else:
            lines.append(cur)
            cur = w
    if cur:
        lines.append(cur)
    return lines


def find_lyric_index(t):
    for idx, (s, e, _, _) in enumerate(LYRICS):
        if s <= t < e:
            return idx
    return None


def load_blender_loop_frames():
    """Muat frame seamless loop dari Blender bila file assets/blender_bg_loop.mp4 tersedia."""
    if not os.path.exists(BLENDER_LOOP_PATH):
        return None
    import cv2
    cap = cv2.VideoCapture(BLENDER_LOOP_PATH)
    frames = []
    while True:
        ok, bgr = cap.read()
        if not ok:
            break
        if bgr.shape[1] != W or bgr.shape[0] != H:
            bgr = cv2.resize(bgr, (W, H), interpolation=cv2.INTER_AREA)
        rgb = cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)
        # Redupkan sedikit agar lirik neon tetap kontras & mudah dibaca
        rgb = (rgb.astype(np.float32) * 0.72).clip(0, 255).astype(np.uint8)
        frames.append(Image.fromarray(rgb, mode="RGB"))
    cap.release()
    return frames if frames else None


def make_watermark_overlay():
    ov = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    if os.path.exists(LOGO_PATH):
        logo = Image.open(LOGO_PATH).convert("RGBA").resize((42, 42), Image.LANCZOS)
        ov.alpha_composite(logo, (38, 30))
        d = ImageDraw.Draw(ov)
        d.text((90, 34), "ROOTY LOOPS", font=FONT_SMALL, fill=(235, 240, 255, 215))
        d.text((90, 54), "Patah Hati Neon  ·  74.56 BPM", font=FONT_TINY, fill=(175, 190, 220, 170))
    return ov


def main():
    print("Analysing audio FFT for neon visualizer...")
    duration, n_frames, bars, bass_env = compute_audio_features(AUDIO_PATH, FPS, n_bars=48)
    print(f"Duration: {duration:.2f}s | Frames: {n_frames} @ {FPS} fps")

    blender_frames = load_blender_loop_frames()
    if blender_frames:
        print(f"Using Blender 3D loop: {BLENDER_LOOP_PATH} ({len(blender_frames)} frames)")
    else:
        print("Blender loop not found; using built-in procedural neon-rain background.")
    base_bg = make_base_background()
    watermark = make_watermark_overlay()

    # Pre-generate rain drops
    rng = np.random.default_rng(7)
    n_drops = 110
    drops_x = rng.uniform(0, W, n_drops)
    drops_y = rng.uniform(0, H, n_drops)
    drops_len = rng.uniform(14, 34, n_drops)
    drops_spd = rng.uniform(9.0, 19.0, n_drops)
    drops_col = rng.integers(0, 2, n_drops)

    ffmpeg = imageio_ffmpeg.get_ffmpeg_exe()
    cmd = [
        ffmpeg,
        "-y",
        # Hanya tampilkan error, agar pipe stderr tidak penuh dan render tidak macet
        "-loglevel", "error",
        "-nostats",
        "-f", "rawvideo",
        "-vcodec", "rawvideo",
        "-s", f"{W}x{H}",
        "-pix_fmt", "rgb24",
        "-r", str(FPS),
        "-i", "-",
        "-i", AUDIO_PATH,
        "-c:v", "libx264",
        "-preset", "fast",
        "-crf", "20",
        "-pix_fmt", "yuv420p",
        "-c:a", "aac",
        "-b:a", "192k",
        "-shortest",
        "-movflags", "+faststart",
        OUTPUT_PATH,
    ]

    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stderr=subprocess.PIPE)
    assert proc.stdin is not None

    # Cache rendered lyric overlays per lyric index so text glow is super fast!
    lyric_cache = {}
    tmp_draw = ImageDraw.Draw(base_bg)

    def get_lyric_layer(idx):
        if idx in lyric_cache:
            return lyric_cache[idx]
        s, e, sec, text = LYRICS[idx]
        is_chorus = sec == "CHORUS"
        is_solo = sec == "SOLO BREAK"
        glow_col = (255, 65, 165) if is_chorus else (75, 220, 255) if is_solo else (195, 120, 255)

        layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        glow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        gd = ImageDraw.Draw(glow)
        ld = ImageDraw.Draw(layer)

        # Section badge
        badge_w = ld.textlength(sec, font=FONT_SMALL) + 28
        bx0 = (W - badge_w) / 2
        ld.rounded_rectangle([bx0, 232, bx0 + badge_w, 264], radius=16, fill=(*glow_col, 55), outline=(*glow_col, 175), width=1)
        ld.text((W / 2, 248), sec, font=FONT_SMALL, fill=(245, 242, 255, 240), anchor="mm")

        # Main lyric (wrapped cleanly)
        lines = wrap_text(tmp_draw, text, FONT_BOLD, W - 200)
        line_h = 62
        y_start = 342 - (len(lines) - 1) * line_h / 2
        for li, line in enumerate(lines):
            yy = y_start + li * line_h
            gd.text((W / 2, yy), line, font=FONT_BOLD, fill=(*glow_col, 220), anchor="mm")
            ld.text((W / 2, yy), line, font=FONT_BOLD, fill=(255, 252, 255, 255), anchor="mm")

        # Dimmed next line preview (subtle lyric video touch)
        if idx + 1 < len(LYRICS) and LYRICS[idx + 1][2] != "SOLO BREAK":
            next_text = LYRICS[idx + 1][3]
            if ld.textlength(next_text, font=FONT_CTX) > W - 240:
                next_text = next_text[:54].rstrip() + "…"
            ld.text((W / 2, y_start + len(lines) * line_h + 26), next_text, font=FONT_CTX, fill=(185, 195, 225, 115), anchor="mm")

        glow = glow.filter(ImageFilter.GaussianBlur(radius=12))
        composed = Image.alpha_composite(glow, layer)
        lyric_cache[idx] = composed
        return composed

    # Intro title card layer (0..25.5s)
    title_layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    tg = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    tgd = ImageDraw.Draw(tg)
    td = ImageDraw.Draw(title_layer)
    tgd.text((W / 2, 326), "Patah Hati Neon", font=FONT_TITLE, fill=(255, 65, 165, 225), anchor="mm")
    td.text((W / 2, 326), "Patah Hati Neon", font=FONT_TITLE, fill=(255, 250, 255, 255), anchor="mm")
    td.text((W / 2, 396), "chill lofi  ·  lyric video  ·  made with Rooty Loops", font=FONT_CTX, fill=(195, 210, 240, 200), anchor="mm")
    tg = tg.filter(ImageFilter.GaussianBlur(radius=16))
    title_composed = Image.alpha_composite(tg, title_layer)

    # Outro card layer (182s+)
    outro_layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    og = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    draw_og = ImageDraw.Draw(og)
    draw_o = ImageDraw.Draw(outro_layer)
    draw_og.text((W / 2, 336), "Patah Hati Neon", font=FONT_TITLE, fill=(90, 215, 255, 180), anchor="mm")
    draw_o.text((W / 2, 336), "Patah Hati Neon", font=FONT_TITLE, fill=(240, 246, 255, 235), anchor="mm")
    draw_o.text((W / 2, 402), "Rooty Loops  ·  Open-source Digital Audio Workstation", font=FONT_CTX, fill=(175, 195, 225, 185), anchor="mm")
    og = og.filter(ImageFilter.GaussianBlur(radius=14))
    outro_composed = Image.alpha_composite(og, outro_layer)

    print("Rendering frames and encoding MP4...")
    for f in range(n_frames):
        t = f / FPS
        if blender_frames:
            frame = blender_frames[f % len(blender_frames)].copy()
            frame.paste(watermark, (0, 0), watermark)
        else:
            frame = base_bg.copy()
        draw = ImageDraw.Draw(frame, "RGBA")

        # Update & draw drifting neon rain
        dx = -2.2
        drops_y += drops_spd
        drops_x += dx
        wrap = drops_y > H + 40
        drops_y[wrap] = -rng.uniform(10, 120, int(wrap.sum()))
        drops_x[wrap] = rng.uniform(0, W + 120, int(wrap.sum()))
        for i in range(n_drops):
            x0, y0 = float(drops_x[i]), float(drops_y[i])
            col = (255, 110, 190, 42) if drops_col[i] == 0 else (110, 225, 255, 38)
            draw.line([(x0, y0), (x0 - 3.2, y0 + float(drops_len[i]))], fill=col, width=1)

        # Beat pulse subtle neon bar glow near horizon
        pulse = float(bass_env[f])
        draw.rectangle([0, H - 140, W, H - 138], fill=(255, 70, 165, int(25 + 60 * pulse)))

        # Audio-reactive neon visualizer (48 symmetrical bars)
        b_vals = bars[f]
        n_b = len(b_vals)
        span_w = W - 220
        step = span_w / n_b
        bar_w = max(4, int(step * 0.56))
        base_y = H - 62
        for i in range(n_b):
            v = float(b_vals[i])
            bh = 4 + v * 92
            x0 = 110 + i * step
            mix = i / max(1, n_b - 1)
            r = int(255 * (1.0 - mix) + 65 * mix)
            g = int(75 * (1.0 - mix) + 220 * mix)
            b = int(170 * (1.0 - mix) + 255 * mix)
            safe_rounded_rect(draw, [x0, base_y - bh, x0 + bar_w, base_y], 3, (r, g, b, int(120 + 125 * v)))
            # Faint wet-asphalt reflection
            rh = bh * 0.34
            safe_rounded_rect(draw, [x0, base_y + 4, x0 + bar_w, base_y + 4 + rh], 2, (r, g, b, int(35 + 45 * v)))

        # Progress bar
        prog = min(1.0, t / max(1e-6, duration))
        draw.rectangle([0, H - 6, W, H], fill=(255, 255, 255, 28))
        draw.rectangle([0, H - 6, int(W * prog), H], fill=(255, 75, 170, 220))

        # Overlay active lyric / title / outro with smooth fade
        rgba = frame.convert("RGBA")
        idx = find_lyric_index(t)
        if idx is not None:
            s, e, _, _ = LYRICS[idx]
            fade_in = min(1.0, max(0.0, (t - s) / 0.35))
            fade_out = min(1.0, max(0.0, (e - t) / 0.35))
            alpha = min(fade_in, fade_out)
            layer = get_lyric_layer(idx)
            if alpha < 0.995:
                arr = np.array(layer, dtype=np.float32)
                arr[:, :, 3] *= alpha
                layer = Image.fromarray(arr.astype(np.uint8), mode="RGBA")
            rgba = Image.alpha_composite(rgba, layer)
        elif t < 25.4:
            fade_in = min(1.0, max(0.0, (t - 0.8) / 1.2))
            fade_out = min(1.0, max(0.0, (25.4 - t) / 1.2))
            alpha = min(fade_in, fade_out)
            if alpha > 0.01:
                arr = np.array(title_composed, dtype=np.float32)
                arr[:, :, 3] *= alpha
                rgba = Image.alpha_composite(rgba, Image.fromarray(arr.astype(np.uint8), mode="RGBA"))
        elif t > 182.0:
            fade_in = min(1.0, max(0.0, (t - 182.0) / 1.5))
            fade_out = min(1.0, max(0.0, (duration - t) / 3.0))
            alpha = min(fade_in, fade_out)
            if alpha > 0.01:
                arr = np.array(outro_composed, dtype=np.float32)
                arr[:, :, 3] *= alpha
                rgba = Image.alpha_composite(rgba, Image.fromarray(arr.astype(np.uint8), mode="RGBA"))

        proc.stdin.write(rgba.convert("RGB").tobytes())
        if f % (FPS * 20) == 0:
            print(f"  {t:5.1f}s / {duration:5.1f}s ({100.0 * f / n_frames:4.1f}%)", flush=True)

    proc.stdin.close()
    err = proc.stderr.read().decode("utf-8", errors="replace")
    ret = proc.wait()
    if ret != 0:
        print("FFmpeg error:\n", err[-2000:], file=sys.stderr)
        sys.exit(ret)

    size_mb = os.path.getsize(OUTPUT_PATH) / (1024 * 1024)
    print(f"Done! Saved {OUTPUT_PATH} ({size_mb:.2f} MB)")


if __name__ == "__main__":
    main()