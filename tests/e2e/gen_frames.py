import json
import math
import os
import random
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

NEED = {
    84: 8_762_313_900,
    85: 10_514_776_600,
    86: 12_617_731_900,
    87: 15_141_278_200,
}

W, H = 430, 152
LINE_H = 16
VISIBLE = 9
BAR_W, BAR_H = 180, 6
FONT = ImageFont.truetype("/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf", 12)

MOBS = [
    ("Gemini-S58", 48_215_300, 31_204_100),
    ("Remover", 37_900_200, 22_310_400),
    ("Venatu", 61_442_700, 40_118_900),
]
ITEMS = ["Jellopy", "Rusty Screw", "Elunium", "Old Card Album", "Mastela Fruit", "Sticky Mucus"]
PLAYERS = ["Robert", "Sinx", "Kafra Lover", "Priestess"]
CHAT = [
    "need party exp 1234 base pls",
    "selling Elunium 50,000z",
    "lol",
    "base 99 job 70 now!",
    "anyone for Juperos?",
]

COLORS = {
    "exp": (255, 255, 255),
    "item": (255, 236, 120),
    "party": (120, 255, 140),
    "sys": (160, 210, 255),
    "dmg": (255, 170, 170),
}


def fmt(n, sep=","):
    return f"{n:,}".replace(",", sep)


def exp_line(rng, base, job):
    style = rng.random()
    if style < 0.7:
        return f"You gained {fmt(base)} Base EXP and {fmt(job)} Job EXP."
    return f"Experience gained: Base {fmt(base)} / Job {fmt(job)}"


def background(rng, t):
    img = Image.new("RGB", (W, H))
    px = img.load()
    ox, oy = t * 7.0, t * 3.0
    for y in range(0, H, 2):
        for x in range(0, W, 2):
            v = math.sin((x + ox) / 23.0) + math.cos((y + oy) / 17.0) + math.sin((x + y + ox) / 41.0)
            r = int(90 + 60 * v) % 256
            g = int(120 + 50 * math.sin(v * 2)) % 256
            b = int(70 + 40 * math.cos(v)) % 256
            c = (max(0, min(255, r)), max(0, min(255, g)), max(0, min(255, b)))
            px[x, y] = c
            if x + 1 < W:
                px[x + 1, y] = c
            if y + 1 < H:
                px[x, y + 1] = c
                if x + 1 < W:
                    px[x + 1, y + 1] = c
    d = ImageDraw.Draw(img)
    for _ in range(3):
        cx, cy = rng.randint(0, W), rng.randint(0, H)
        rad = rng.randint(6, 20)
        col = (rng.randint(150, 255), rng.randint(150, 255), rng.randint(100, 255))
        d.ellipse([cx - rad, cy - rad, cx + rad, cy + rad], fill=col)
    return img


def render_chat(rng, lines, t, glitch):
    bg = background(rng, t).convert("RGBA")
    shade = Image.new("RGBA", (W, H), (0, 0, 0, 150))
    img = Image.alpha_composite(bg, shade)
    d = ImageDraw.Draw(img)
    vis = lines[-VISIBLE:]
    y0 = H - 4 - LINE_H * len(vis)
    for i, (text, kind) in enumerate(vis):
        y = y0 + i * LINE_H
        d.text((5, y + 1), text, font=FONT, fill=(0, 0, 0, 255))
        d.text((4, y), text, font=FONT, fill=COLORS[kind] + (255,))
    if glitch:
        gx, gy = rng.randint(0, W - 200), rng.randint(0, H - 60)
        d.rectangle([gx, gy, gx + 200, gy + 60], fill=(235, 235, 220, 255), outline=(40, 40, 40, 255))
        d.text((gx + 6, gy + 6), "Item: Elunium", font=FONT, fill=(20, 20, 20, 255))
        d.text((gx + 6, gy + 24), "Weight 10 / Price 2,000z", font=FONT, fill=(20, 20, 20, 255))
    return img.convert("RGB")


def render_bar(frac):
    img = Image.new("RGB", (BAR_W, BAR_H), (30, 30, 40))
    d = ImageDraw.Draw(img)
    fill_px = int(math.floor(frac * BAR_W))
    if fill_px > 0:
        d.rectangle([0, 0, fill_px - 1, BAR_H - 1], fill=(64, 128, 240))
    return img


def main():
    out = Path(sys.argv[1])
    ticks = int(sys.argv[2]) if len(sys.argv) > 2 else 1200
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 7
    out.mkdir(parents=True, exist_ok=True)
    rng = random.Random(seed)
    level = 85
    exp = int(0.78 * NEED[level])
    lines = [("Welcome to Ragnarok Zero!", "sys"), ("You have entered Juperos.", "sys"), ("Picked up Jellopy x 1", "item")]
    truth_base = 0
    truth_job = 0
    truth_lines = 0
    next_kill = 2
    events = []
    kmin = int(os.environ.get("KILL_MIN", "3"))
    kmax = int(os.environ.get("KILL_MAX", "11"))
    aoe = float(os.environ.get("AOE", "0.15"))
    glitch_p = float(os.environ.get("GLITCH", "0.012"))
    idle_from = int(os.environ.get("IDLE_FROM", "-1"))
    idle_to = int(os.environ.get("IDLE_TO", "-1"))
    death_at = int(os.environ.get("DEATH_AT", "-1"))
    for t in range(ticks):
        new = []
        gained = (0, 0)
        if t == death_at:
            new.append(("You have died. EXP penalty applied.", "sys"))
            exp = max(0, exp - int(0.01 * NEED[level]))
        if idle_from <= t < idle_to:
            next_kill = max(next_kill, idle_to)
        if t >= next_kill:
            n_kills = 1 if rng.random() > aoe else rng.randint(2, 5)
            for _ in range(n_kills):
                mob = rng.choice(MOBS[:2]) if rng.random() < 0.8 else MOBS[2]
                base, job = mob[1], mob[2]
                if rng.random() < 0.15:
                    new.append((f"Critical! {fmt(rng.randint(10000, 99999))} damage", "dmg"))
                new.append((exp_line(rng, base, job), "exp"))
                gained = (gained[0] + base, gained[1] + job)
                if rng.random() < 0.45:
                    new.append((f"Picked up {rng.choice(ITEMS)} x {rng.randint(1, 3)}", "item"))
            next_kill = t + rng.randint(kmin, kmax)
        if rng.random() < 0.05:
            new.append((f"{rng.choice(PLAYERS)} : {rng.choice(CHAT)}", "party"))
        lines.extend(new)
        lines = lines[-40:]
        if t > 0:
            truth_base += gained[0]
            truth_job += gained[1]
            truth_lines += sum(1 for _, k in new if k == "exp")
        exp += gained[0]
        while exp >= NEED[level]:
            exp -= NEED[level]
            level += 1
        frac = exp / NEED[level]
        glitch = rng.random() < glitch_p
        render_chat(rng, lines, t, glitch).save(out / f"chat_{t:05d}.png")
        render_bar(frac).save(out / f"bar_{t:05d}.png")
        events.append({"t": t, "new": [x for x, _ in new], "level": level, "frac": frac, "glitch": glitch})
    meta = {
        "ticks": ticks,
        "dt": 1.0,
        "start_level": 85,
        "end_level": level,
        "truth_base": truth_base,
        "truth_job": truth_job,
        "truth_lines": truth_lines,
    }
    (out / "meta.json").write_text(json.dumps(meta, indent=1))
    (out / "events.json").write_text(json.dumps(events))
    print(json.dumps(meta))


if __name__ == "__main__":
    main()
