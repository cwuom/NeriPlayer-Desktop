#!/usr/bin/env python3
"""Draw the README illustrations as self-contained SVG files.

    python3 docs/images/readme/draw.py <covers directory>

The covers are the demo artwork of the Android README and the website (startrail.jpg, seaside-signal.jpg,
paper-planets.jpg, daylight-route.jpg). Animations use CSS only, stop for readers who ask their system
for less motion, and every picture is complete as a still image. The script needs Pillow.
"""
import base64
import math
import sys
from io import BytesIO
from pathlib import Path

from PIL import Image

OUT = Path(__file__).resolve().parent
FONT = "-apple-system, 'PingFang SC', 'Microsoft YaHei', 'Noto Sans CJK SC', 'Segoe UI', sans-serif"
STILL = "@media (prefers-reduced-motion:reduce){*{animation:none!important}.move{display:none}}"
# Screen colours follow each cover, as in the app: (top, bottom, accent)
SONGS = {
    "startrail": ("#3c3163", "#1a1730", "#c9b6ff"),
    "seaside-signal": ("#1f5560", "#10262d", "#8fe3d9"),
    "paper-planets": ("#5a4424", "#241b10", "#f6c56b"),
    "daylight-route": ("#2f5f86", "#142838", "#9fd3ff"),
}
TITLES = {"startrail": ("星轨", "Startrail"), "seaside-signal": ("海边的信号", "Seaside Signal"),
          "paper-planets": ("Paper Planets", "Paper Planets"), "daylight-route": ("白昼航线", "Daylight Route")}
BARS = ((0.45, 0.0), (0.85, 0.22), (0.6, 0.41), (1.0, 0.13), (0.5, 0.33))
HEART = "M0 9C-14 -1 -11 -12 -4.500 -12C-2 -12 0 -10 0 -8C0 -10 2 -12 4.500 -12C11 -12 14 -1 0 9Z"
# One lyric line and its translation, sung word by word: (words, separator, translation)
LINES = {
    "zh": (("原", "文", "与", "译", "文", "一", "同", "亮", "起"), "", "Original and translation light up as one"),
    "en": (("Every", "word", "lands", "right", "on", "the", "beat"), " ", "每个字都落在节拍上"),
}
SOURCES = {
    "zh": ([("网易云音乐", "#f28b8b", 1), ("哔哩哔哩", "#7cc8f5", 2), ("YouTube Music", "#f5b066", 0),
            ("电脑里的文件", "#86d9a8", 3)], "同一个播放队列",
           ["Paper Planets", "星轨", "白昼航线", "雨后电台"], "示意图，歌名取自演示曲"),
    "en": ([("NetEase Cloud Music", "#f28b8b", 1), ("Bilibili", "#7cc8f5", 2), ("YouTube Music", "#f5b066", 0),
            ("Files on your computer", "#86d9a8", 3)], "One queue",
           ["Paper Planets", "Startrail", "Daylight Route", "After-Rain Radio"], "Illustration with demo song names"),
}


class Picture:
    """An SVG under construction: shapes in order, covers once each, and one style sheet."""

    def __init__(self, width, height, covers, glow, lang=0):
        self.width, self.height, self.covers, self.lang = width, height, covers, lang
        self.body, self.defs, self.css, self.used = [], [], [], set()
        self.defs.append(f'<radialGradient id="glow" cx="50%" cy="38%" r="70%"><stop offset="0" stop-color="{glow}" '
                         'stop-opacity=".34"/><stop offset="1" stop-color="#14141c" stop-opacity="0"/></radialGradient>')

    def add(self, *shapes):
        self.body += shapes

    def style(self, *rules):
        self.css += rules

    def cover(self, name, x, y, size):
        """Place a cover; the picture data is stored once and reused."""
        if name not in self.used:
            self.used.add(name)
            data = BytesIO()
            Image.open(self.covers / f"{name}.jpg").convert("RGB").resize((260, 260), Image.LANCZOS).save(
                data, "JPEG", quality=82, optimize=True)
            self.defs.append(
                f'<clipPath id="c-{name}"><rect width="100" height="100" rx="13"/></clipPath><g id="{name}" clip-path="url(#c-{name})">'
                f'<image width="100" height="100" href="data:image/jpeg;base64,{base64.b64encode(data.getvalue()).decode()}"/></g>')
        return f'<use href="#{name}" transform="translate({x} {y}) scale({size / 100})"/>'

    def screen(self, name):
        """The id of a screen gradient for a song."""
        key = f"s-{name}"
        if key not in self.used:
            self.used.add(key)
            top, bottom, _ = SONGS[name]
            self.defs.append(f'<linearGradient id="{key}" x1="0" y1="0" x2=".4" y2="1"><stop stop-color="{top}"/>'
                             f'<stop offset="1" stop-color="{bottom}"/></linearGradient>')
        return f"url(#{key})"

    def save(self, name):
        path = OUT / f"{name}.svg"
        path.write_text("\n".join([
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {self.width} {self.height}" font-family="{FONT}">',
            f"<style>{''.join(self.css)}{STILL}</style>", f"<defs>{''.join(self.defs)}</defs>",
            f'<rect width="{self.width}" height="{self.height}" rx="40" fill="#14141c"/>',
            f'<rect width="{self.width}" height="{self.height}" rx="40" fill="url(#glow)"/>',
            *self.body, "</svg>", ""]), encoding="utf-8")
        print(f"{path.name}: {self.width}x{self.height}, {path.stat().st_size // 1024} KB")


def text(x, y, size, fill, body, more=""):
    return f'<text x="{x}" y="{y}" font-size="{size}" fill="{fill}" {more}>{body.replace("&", "&amp;")}</text>'


def bars(x, y, height, colour, width=9, gap=7):
    """Five level bars. Every device gets the same timing, so they always move as one."""
    return "".join(
        f'<rect class="bar" x="{x + i * (width + gap):.1f}" y="{y - height * scale:.1f}" width="{width}" '
        f'height="{height * scale:.1f}" rx="{width / 2}" fill="{colour}" style="animation-delay:-{delay}s"/>'
        for i, (scale, delay) in enumerate(BARS))


def heart(x, y, scale, fill, more=""):
    return f'<g transform="translate({x} {y}) scale({scale})"><path d="{HEART}" fill="{fill}" {more}/></g>'


def controls(cx, cy, colour="#fff", scale=1.0):
    return (f'<g fill="{colour}" transform="translate({cx} {cy}) scale({scale})"><rect x="-13" y="-16" width="9" height="32" rx="3"/>'
            '<rect x="4" y="-16" width="9" height="32" rx="3"/><path d="M56 -13l18 13l-18 13z"/><rect x="75" y="-13" width="5" height="26" rx="2"/>'
            '<path d="M-56 -13l-18 13l18 13z"/><rect x="-80" y="-13" width="5" height="26" rx="2"/></g>')


def phone(pic, x, y, width, height, songs, titled=True):
    """A phone with a cover, title, progress bar, and controls. With two songs it changes mid-loop."""
    pad = width * 0.09 + 4
    art = width - 2 * pad
    out = [f'<rect x="{x}" y="{y}" width="{width}" height="{height}" rx="{width * .12:.0f}" fill="#08080c" stroke="#54546a" stroke-width="3"/>']
    for name, css in zip(songs, ("first", "second") if len(songs) > 1 else ("",)):
        out.append(f'<g class="{css}"><rect x="{x + 8}" y="{y + 8}" width="{width - 16}" height="{height - 16}" rx="{width * .09:.0f}" fill="{pic.screen(name)}"/>'
                   + pic.cover(name, x + pad, y + pad + width * .06, art)
                   + (text(x + width / 2, y + art + width * .32, width * .086, "#fff", TITLES[name][pic.lang], 'font-weight="600" text-anchor="middle"') if titled else "") + "</g>")
    if titled:
        line = y + art + width * .41
        out.append(f'<rect x="{x + pad}" y="{line}" width="{art}" height="7" rx="3.5" fill="#fff" fill-opacity=".22"/>'
                   f'<rect class="grow" x="{x + pad}" y="{line}" width="{art}" height="7" rx="3.5" fill="{SONGS[songs[0]][2]}" style="transform-origin:{x + pad}px 0"/>'
                   + controls(x + width / 2, line + width * .17, scale=width / 290))
    return "".join(out)


def laptop(pic, x, y, width, songs, titled=True):
    """A laptop showing the app: sidebar, cover, title, lyric lines, and the bar at the bottom."""
    height = width * 0.62
    base = width * 0.1
    out = [f'<rect x="{x}" y="{y}" width="{width}" height="{height:.0f}" rx="{width * .045:.0f}" fill="#08080c" stroke="#54546a" stroke-width="3"/>',
           f'<path d="M{x - base:.0f} {y + height:.0f}h{width + 2 * base:.0f}l-{width * .035:.0f} {width * .055:.0f}a14 14 0 0 1-12 6h-{width + 2 * base - width * .07 - 24:.0f}a14 14 0 0 1-12-6z" fill="#3a3a4c"/>',
           f'<rect x="{x + width * .4:.0f}" y="{y + height:.0f}" width="{width * .2:.0f}" height="{width * .02:.0f}" rx="4" fill="#23232f"/>']
    side, art = width * .17, height * .5
    for name, css in zip(songs, ("first", "second") if len(songs) > 1 else ("",)):
        left = x + side + width * .06
        words = left + art + width * .05
        room = x + width * .94 - words
        shapes = [f'<rect x="{x + 9}" y="{y + 9}" width="{width - 18}" height="{height - 18:.0f}" rx="{width * .03:.0f}" fill="{pic.screen(name)}"/>',
                  f'<path d="M{x + side:.0f} {y + 9}V{y + height - 9:.0f}" stroke="#fff" stroke-opacity=".12" stroke-width="2"/>',
                  "".join(f'<rect x="{x + 9 + width * .025:.0f}" y="{y + height * (.12 + i * .1):.0f}" width="{side * w:.0f}" height="{height * .035:.0f}" rx="4" fill="#fff" fill-opacity="{o}"/>'
                          for i, (w, o) in enumerate(((.62, .7), (.48, .3), (.55, .3), (.4, .3), (.58, .18), (.45, .18)))),
                  pic.cover(name, round(left), round(y + height * .14), art)]
        if titled:
            shapes.append(text(round(words), round(y + height * .23), round(width * .052), "#fff", TITLES[name][pic.lang], 'font-weight="600"'))
        shapes += [f'<rect x="{words:.0f}" y="{y + height * (.32 + i * .1):.0f}" width="{room * w:.0f}" height="{height * .04:.0f}" rx="{height * .02:.0f}" fill="#fff" fill-opacity="{o}"/>'
                   for i, (w, o) in enumerate(((.7, .28), (.92, .85), (.6, .28), (.8, .16)))]
        bar = y + height * .86
        shapes.append(f'<rect x="{left:.0f}" y="{bar:.0f}" width="{x + width * .94 - left:.0f}" height="7" rx="3.5" fill="#fff" fill-opacity=".22"/>'
                      f'<rect class="grow" x="{left:.0f}" y="{bar:.0f}" width="{x + width * .94 - left:.0f}" height="7" rx="3.5" fill="{SONGS[name][2]}" style="transform-origin:{left:.0f}px 0"/>')
        out.append(f'<g class="{css}">{"".join(shapes)}</g>')
    return "".join(out)


def change_song(pic, seconds):
    """Rules for two songs taking turns on every device at the same moment."""
    pic.style(f".first{{animation:one {seconds}s infinite}}.second{{opacity:0;animation:two {seconds}s infinite}}",
              "@keyframes one{0%,42%{opacity:1}45%,93%{opacity:0}96%,100%{opacity:1}}",
              "@keyframes two{0%,42%{opacity:0}45%,93%{opacity:1}96%,100%{opacity:0}}",
              f".grow{{transform:scaleX(.4);animation:grow {seconds}s linear infinite}}@keyframes grow{{0%{{transform:scaleX(.2)}}42%{{transform:scaleX(.62)}}"
              "45%{transform:scaleX(.02)}93%{transform:scaleX(.5)}96%,100%{transform:scaleX(.2)}}",
              ".wave{stroke-dasharray:2 18;animation:run 1.2s linear infinite}@keyframes run{to{stroke-dashoffset:-20}}.back{animation-direction:reverse}",
              ".float{animation:float 5s ease-in-out infinite alternate}@keyframes float{to{transform:translateY(-10px)}}")
    pic.defs.append('<linearGradient id="cloud" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#6b5cae"/><stop offset="1" stop-color="#2f2a4e"/></linearGradient>')


CLOUD = "M-128 70a62 62 0 0 1-8-123a92 92 0 0 1 172-42a74 74 0 0 1 112 44a61 61 0 0 1 8 121z"


def cloud(pic, lang):
    """Two people far apart in one room: one skips, and both screens change song together."""
    you, friend, tag, note = (("你的电脑", "朋友的手机", "云端房间", "一个人切歌，两边一起换"),
                              ("Your computer", "Your friend's phone", "Cloud room", "One skips, both change"))[lang]
    change_song(pic, 10)
    pic.style(".tap{opacity:0;transform-box:fill-box;transform-origin:center;animation:tap 10s infinite}",
              "@keyframes tap{0%,33%{opacity:0;transform:scale(.3)}36%{opacity:.6}41%,100%{opacity:0;transform:scale(1.5)}}",
              ".ping{opacity:0;animation:ping 10s linear infinite}",
              "@keyframes ping{0%,36%{opacity:0;transform:translateX(0)}37%{opacity:1}42%{opacity:1;transform:translateX(420px)}43%,100%{opacity:0;transform:translateX(420px)}}")
    songs = ("startrail", "daylight-route")
    pic.add('<path class="wave" d="M700 262H1170" fill="none" stroke="#c9b6ff" stroke-width="7" stroke-linecap="round"/>',
            '<path class="wave back" d="M700 300H1170" fill="none" stroke="#8fc8ff" stroke-width="7" stroke-linecap="round" stroke-opacity=".7"/>',
            f'<g class="float"><path transform="translate(926 286) scale(.92)" d="{CLOUD}" fill="url(#cloud)" stroke="#9f8fe0" stroke-opacity=".6" stroke-width="3"/>',
            text(934, 292, 40, "#fff", tag, 'font-weight="600" text-anchor="middle"'),
            '<circle cx="903" cy="324" r="12" fill="#c9b6ff"/><circle cx="965" cy="324" r="12" fill="#8fc8ff"/><path d="M918 324H950" stroke="#fff" stroke-width="4" stroke-opacity=".5"/></g>',
            '<circle class="ping move" cx="712" cy="281" r="13" fill="#ffd27d"/>',
            laptop(pic, 120, 108, 540, songs), phone(pic, 1200, 50, 280, 460, songs),
            '<circle class="tap move" cx="600" cy="396" r="34" fill="#fff"/>',
            text(390, 572, 32, "#d5d5e2", you, 'text-anchor="middle"'), text(1340, 572, 32, "#d5d5e2", friend, 'text-anchor="middle"'),
            text(934, 440, 34, "#b9b9cc", note, 'text-anchor="middle"'))


def beat(pic):
    pic.style(".bar{transform-box:fill-box;transform-origin:bottom;animation:beat .52s ease-in-out infinite alternate}",
              "@keyframes beat{from{transform:scaleY(.28)}to{transform:scaleY(1)}}")


def lan(pic, lang):
    """Every device buffers, reports ready, and then starts at one agreed moment."""
    host, ready, same, before, after = (("房主的电脑", "准备好了", "约好的同一刻", "先各自备好歌", "然后一起出声"),
                                        ("Host computer", "Ready", "The agreed moment", "Everyone loads the song", "Then they all start together"))[lang]
    accent, gold = SONGS["seaside-signal"][2], "#ffd27d"
    phones = ((90, 176), (320, 176), (1102, 176), (1332, 176))
    beat(pic)
    pic.style(".on{animation:on 10s infinite}@keyframes on{0%,34.9%{opacity:0}35%,96%{opacity:1}99%,100%{opacity:0}}",
              ".grow{transform:scaleX(.42)}.link{stroke-dasharray:2 18;animation:run .9s linear infinite}@keyframes run{to{stroke-dashoffset:-20}}",
              ".flash{opacity:.55;animation:flash 10s infinite}@keyframes flash{0%,34%{opacity:.55}35%{opacity:1}42%,100%{opacity:.8}}",
              ".lane{animation:lane 10s linear infinite}@keyframes lane{0%,35%{clip-path:inset(0 100% 0 0);opacity:1}94%{clip-path:inset(0 0 0 0);opacity:1}98%{clip-path:inset(0 0 0 0);opacity:0}100%{clip-path:inset(0 100% 0 0);opacity:0}}")
    done = (24, 28, 11, 17, 21)
    for i, at in enumerate(done):
        pic.style(f".r{i}{{opacity:0;animation:r{i} 10s infinite}}@keyframes r{i}{{0%,{at}%{{opacity:0}}{at + 1}%,34%{{opacity:1}}34.9%,100%{{opacity:0}}}}",
                  f".l{i}{{animation:l{i} 10s ease-out infinite}}@keyframes l{i}{{0%{{transform:scaleX(0)}}{at}%,96%{{transform:scaleX(1)}}99%,100%{{transform:scaleX(0)}}}}")
    pic.add("".join(f'<path class="link" d="{d}" fill="none" stroke="{accent}" stroke-opacity=".8" stroke-width="6" stroke-linecap="round"/>'
                    for d in ("M560 200C520 120 450 110 410 160", "M590 90C480 24 210 24 180 160", "M1040 200C1080 120 1150 110 1190 160", "M1010 90C1120 24 1390 24 1420 160")))
    pic.add(laptop(pic, 570, 96, 460, ("seaside-signal",), titled=False),
            f'<rect x="{800 - (76, 92)[lang]}" y="{440}" width="{(152, 184)[lang]}" height="40" rx="20" fill="{accent}"/>',
            text(800, 468, 23, "#0f2b2f", host, 'text-anchor="middle" font-weight="600"'),
            f'<g class="on">{bars(918, 330, 60, accent, 10, 6)}</g>')
    for i, (x, y) in enumerate(phones):
        slot = i if i < 2 else i + 1
        pic.add(phone(pic, x, y, 180, 290, ("seaside-signal",), titled=False),
                f'<g class="on">{bars(x + 55, y + 262, 62, accent, 10, 5)}</g>',
                f'<g class="r{slot}">{text(x + 90, y + 236, 23, "#fff", ready, "text-anchor=" + chr(34) + "middle" + chr(34))}</g>')
    top, start, right, step = 560, 520, 1504, 30
    pic.add(f'<rect x="60" y="{top}" width="1480" height="{5 * step + 44}" rx="28" fill="#0e0e15" fill-opacity=".7"/>')
    count = (right - start - 20) // 14
    level = [0.24 + 0.76 * abs(math.sin(i * 0.31) * math.sin(i * 0.083 + 0.7)) ** 0.8 * (0.62 + 0.38 * math.sin(i * 1.7) ** 2) for i in range(count)]
    wave = "".join(f'<rect x="{start + 20 + i * 14}" y="{-12 * v:.1f}" width="8" height="{24 * v:.1f}" rx="4"/>' for i, v in enumerate(level))
    pic.defs.append(f'<g id="wave" fill="{accent}">{wave}</g>')
    for i in range(5):
        y = top + 37 + i * step
        pic.add(f'<rect x="96" y="{y - 8}" width="{start - 116}" height="16" rx="8" fill="#2c2c3c"/>',
                f'<rect class="l{i}" x="96" y="{y - 8}" width="{start - 116}" height="16" rx="8" fill="#6d6d8e" style="transform-origin:96px 0"/>',
                f'<g class="lane"><use href="#wave" y="{y}"/></g>')
    pic.add(f'<rect class="flash" x="{start - 4}" y="{top - 24}" width="8" height="{5 * step + 92}" rx="4" fill="{gold}"/>',
            text(start + 22, top - 16, 30, gold, same, 'font-weight="600"'),
            text(96, top + 5 * step + 92, 32, "#a9a9bd", before), text(start + 22, top + 5 * step + 92, 32, "#e8e8f2", after))


FOLDER = ('<path d="M-52 -30h36l12 14h56a8 8 0 0 1 8 8v40a8 8 0 0 1-8 8h-104a8 8 0 0 1-8-8v-54a8 8 0 0 1 8-8z" fill="{0}"/>'
          '<g transform="translate(-3 8)" fill="#1c2b40"><circle cx="-7" cy="13" r="8"/><path d="M-3 13V-16L17 -20V-10L3 -7V13z"/></g>')


def appear(pic, seconds, moments):
    """Hearts that light up one place after another."""
    for name, at in moments:
        pic.style(f".h{name}{{transform-box:fill-box;transform-origin:center;animation:h{name} {seconds}s infinite}}@keyframes h{name}{{0%,{at}%{{opacity:0;transform:scale(.2)}}"
                  f"{at + 3}%{{opacity:1;transform:scale(1.35)}}{at + 6}%,94%{{opacity:1;transform:scale(1)}}98%,100%{{opacity:0;transform:scale(1)}}}}")


def sync(pic, lang):
    """Like a song on the computer; the change goes to the reader's own storage and reaches the other devices."""
    here, own, there, other, rows, note = (
        ("电脑上点个红心", "你自己的仓库", "手机", "另一台电脑", ("歌单", "收藏", "听歌统计"), "几秒后自动上传，另外几台下次同步就有了"),
        ("Like a song", "Your own storage", "Phone", "Another computer", ("Playlists", "Favorites", "Statistics"),
         "Uploads in seconds, others catch up on the next sync"))[lang]
    red, accent, song = "#ff6b7f", "#8fc8ff", "paper-planets"
    outline = 'stroke="#fff" stroke-width="1.8"'
    pic.style(".tap{opacity:0;transform-box:fill-box;transform-origin:center;animation:tap 9s infinite}",
              "@keyframes tap{0%,7%{opacity:0;transform:scale(.3)}10%{opacity:.7}16%,100%{opacity:0;transform:scale(1.7)}}",
              ".grow{transform:scaleX(.42)}.line{stroke-dasharray:2 18;animation:run 1.2s linear infinite}@keyframes run{to{stroke-dashoffset:-20}}",
              ".glow{animation:glow 9s infinite}@keyframes glow{0%,34%{stroke-opacity:.35}38%{stroke-opacity:1}60%,100%{stroke-opacity:.35}}")
    appear(pic, 9, (("p", 10), ("b", 36), ("d", 64)))
    for name, start, end, dx, dy in (("up", 14, 34, 104, 0), ("ca", 42, 62, 210, -60), ("cb", 42, 62, 150, 100)):
        pic.style(f".{name}{{opacity:0;animation:{name} 9s ease-in-out infinite}}@keyframes {name}{{0%,{start}%{{opacity:0;transform:translate(0,0)}}{start + 2}%{{opacity:1}}"
                  f"{end - 1}%{{opacity:1}}{end}%,100%{{opacity:0;transform:translate({dx}px,{dy}px)}}}}")
    pic.add(f'<g fill="none" stroke="{accent}" stroke-width="7" stroke-linecap="round" stroke-opacity=".75"><path class="line" d="M612 280H700"/>'
            '<path class="line" d="M1050 250L1250 190"/><path class="line" d="M1050 330L1160 410"/></g>')
    pic.add(laptop(pic, 100, 100, 470, (song,)), '<circle cx="520" cy="322" r="26" fill="#000" fill-opacity=".45"/>',
            heart(520, 324, 1.3, "none", outline), f'<g class="hp">{heart(520, 324, 1.3, red)}</g>', '<circle class="tap move" cx="520" cy="322" r="32" fill="#fff"/>')
    pic.add(f'<rect class="glow" x="710" y="92" width="330" height="376" rx="34" fill="#20202e" stroke="{accent}" stroke-width="4"/>',
            f'<g transform="translate(875 158)">{FOLDER.format(accent)}</g>', text(875, 242, 33, "#fff", own, 'font-weight="600" text-anchor="middle"'),
            text(875, 278, 24, "#a9a9bd", "GitHub / WebDAV", 'text-anchor="middle"'))
    for i, name in enumerate(rows):
        y = 304 + i * 50
        pic.add(f'<rect x="740" y="{y}" width="270" height="40" rx="12" fill="#2e2e40"/>', text(764, y + 28, 24, "#e0e0ec", name))
    pic.add(f'<g class="hb">{heart(982, 376, 1.05, red)}</g>')
    pic.add(phone(pic, 1290, 40, 150, 236, (song,), titled=False), heart(1365, 240, 1.4, "none", outline), f'<g class="hd">{heart(1365, 240, 1.4, red)}</g>',
            text(1470, 170, 26, "#d5d5e2", there), laptop(pic, 1200, 330, 270, (song,), titled=False),
            heart(1438, 460, 0.9, "none", outline), f'<g class="hd">{heart(1438, 460, 0.9, red)}</g>', text(1335, 552, 26, "#d5d5e2", other, 'text-anchor="middle"'))
    for name, x, y in (("up", 600, 280), ("ca", 1050, 250), ("cb", 1050, 330)):
        pic.add(f'<g class="{name} move"><circle cx="{x}" cy="{y}" r="27" fill="{red}" fill-opacity=".25"/>{heart(x, y + 2, 1.25, red)}</g>')
    pic.add(text(335, 552, 30, "#d5d5e2", here, 'text-anchor="middle"'), text(875, 552, (28, 24)[lang], "#a9a9bd", note, 'text-anchor="middle"'))


def sung(pic, x, y, size, lang, colour, lit=6, seconds=5, anchor="middle", outline=False):
    """A lyric line that lights up word by word; without animation it stands half sung."""
    words, gap, _ = LINES[lang]
    shadow = ' stroke="#000" stroke-opacity=".55" stroke-width="6" paint-order="stroke" stroke-linejoin="round"' if outline else ""
    base = text(x, y, size, "#fff", gap.join(words), f'fill-opacity="{.95 if outline else .34}" font-weight="700" text-anchor="{anchor}"{shadow}')
    spans = []
    for i, word in enumerate(words):
        at = 6 + i * 74 / len(words)
        pic.style(f".w{i}{{animation:w{i} {seconds}s linear infinite}}@keyframes w{i}{{0%,{at:.1f}%{{fill-opacity:0}}{at + 5:.1f}%,95%{{fill-opacity:1}}99%,100%{{fill-opacity:0}}}}")
        spans.append(f'<tspan class="w{i}" fill-opacity="{int(i < lit)}">{word}{gap if i + 1 < len(words) else ""}</tspan>')
    return base + f'<text x="{x}" y="{y}" font-size="{size}" fill="{colour}" font-weight="700" text-anchor="{anchor}">{"".join(spans)}</text>'


def document(x, y, width, height, seed=0):
    """Some other program's window, with lines of text."""
    rows = "".join(f'<rect x="{x + width * .07:.0f}" y="{y + 76 + i * (height - 90) / 9:.0f}" width="{width * (.32 + .52 * abs(math.sin(i * 1.9 + seed))):.0f}" '
                   f'height="{height * .03:.0f}" rx="4" fill="#fff" fill-opacity="{.3 if i % 4 == 0 else .13}"/>' for i in range(9))
    dots = "".join(f'<circle cx="{x + 28 + i * 22}" cy="{y + 24}" r="6" fill="{c}"/>' for i, c in enumerate(("#f2807b", "#f5c36b", "#86d9a8")))
    return (f'<rect x="{x}" y="{y}" width="{width}" height="{height}" rx="18" fill="#23232e" stroke="#3c3c4c" stroke-width="2"/>'
            f'<path d="M{x} {y + 48}H{x + width}" stroke="#3c3c4c" stroke-width="2"/>{dots}{rows}')


def desktop_lyrics(pic, lang):
    """Lyrics floating above other programs, and the same song in the tray and on the media keys."""
    key = ("zh", "en")[lang]
    labels = (("写东西的时候，歌词就浮在上面", "托盘", "媒体键"), ("Lyrics float above whatever you are doing", "Tray", "Media keys"))[lang]
    accent = SONGS["startrail"][2]
    pic.style(".bob{animation:bob 6s ease-in-out infinite alternate}@keyframes bob{to{transform:translateY(-8px)}}")
    beat(pic)
    pic.add(document(90, 40, 760, 410), document(700, 100, 810, 380, 2),
            '<path d="M0 548H1600V580a40 40 0 0 1-40 40H40a40 40 0 0 1-40-40z" fill="#0d0d13" fill-opacity=".85"/>',
            "".join(f'<rect x="{620 + i * 62}" y="563" width="42" height="42" rx="11" fill="{c}" fill-opacity=".8"/>' for i, c in enumerate(("#4a4a5c", "#5d6f9b", "#6a5a8e", "#4f7f78", "#7a6348"))),
            f'<rect x="1290" y="562" width="250" height="44" rx="14" fill="#262633"/>', pic.cover("startrail", 1300, 568, 32), bars(1346, 596, 24, accent, 5, 4),
            text(1400, 592, 21, "#d5d5e2", labels[1]),
            '<g class="bob"><rect x="330" y="286" width="940" height="164" rx="30" fill="#100f18" fill-opacity=".72"/>',
            sung(pic, 800, 364, (60, 54)[lang], key, accent, outline=True),
            text(800, 418, 28, "#fff", LINES[key][2], 'fill-opacity=".85" text-anchor="middle"'), "</g>",
            f'<g transform="translate(60 562)">' + "".join(f'<rect x="{i * 58}" width="50" height="44" rx="10" fill="#2f2f3d" stroke="#4a4a5c"/>' for i in range(3)) +
            '<g fill="#d5d5e2"><path d="M32 13l-14 9l14 9z"/><rect x="14" y="13" width="4" height="18" rx="2"/><rect x="75" y="13" width="6" height="18" rx="2"/><rect x="86" y="13" width="6" height="18" rx="2"/><path d="M133 13l14 9l-14 9z"/><rect x="147" y="13" width="4" height="18" rx="2"/></g></g>',
            text(248, 592, 21, "#d5d5e2", labels[2]), text(800, 526, 26, "#b9b9cc", labels[0], 'text-anchor="middle"'))


def sources(pic, lang):
    """Songs from every source flowing into one queue."""
    places, title, songs, caption = SOURCES[("zh", "en")[lang]]
    pic.style(".flow{stroke-dasharray:2 34;animation:flow 1.3s linear infinite}@keyframes flow{to{stroke-dashoffset:-36}}")
    pic.add('<rect x="900" y="50" width="640" height="472" rx="32" fill="#24242e"/>', text(940, 112, 34, "#f2f2f7", title, 'font-weight="600"'))
    for index, (name, colour, place) in enumerate(places):
        y, row = 112 + index * 116, 188 + place * 88
        path = f'd="M560 {y} C 740 {y}, 740 {row}, 920 {row}" fill="none" stroke="{colour}"'
        pic.add(f'<path {path} stroke-width="5" stroke-opacity="0.4"/>', f'<path class="flow" {path} stroke-width="7" stroke-linecap="round"/>',
                f'<rect x="60" y="{y - 42}" width="500" height="84" rx="24" fill="#2c2c38"/>', f'<circle cx="108" cy="{y}" r="13" fill="{colour}"/>',
                text(146, y + 12, 34, "#f2f2f7", name), f'<rect x="920" y="{row - 36}" width="600" height="72" rx="20" fill="#33333f"/>',
                f'<rect x="920" y="{row - 36}" width="10" height="72" rx="5" fill="{colour}"/>', text(958, row + 10, 26, "#a3a3b3", str(place + 1)),
                text(1000, row + 11, 32, "#f2f2f7", songs[place]), text(1496, row + 9, 22, colour, name, 'text-anchor="end"'))
    pic.add(text(60, 552, 20, "#7d7d8c", caption))


# The first-screen pictures, 840x299, sit in a table beside a headline.

def highlight_lyrics(pic, lang):
    accent, key = SONGS["startrail"][2], ("zh", "en")[lang]
    pic.add(f'<rect width="840" height="299" rx="40" fill="{pic.screen("startrail")}"/>', pic.cover("startrail", 54, 64, 172),
            text(268, 74, 26, "#fff", ("每个字都落在节拍上", "Wherever the song may come from")[lang], 'fill-opacity=".22" font-weight="600"'),
            sung(pic, 268, 150, (52, 32)[lang], key, accent, anchor="start"), text(268, 192, 24, "#fff", LINES[key][2], 'fill-opacity=".6"'),
            text(268, 256, 26, "#fff", ("每一个采样原样抵达", "Every sample arrives untouched")[lang], 'fill-opacity=".22" font-weight="600"'))


def highlight_desktop_lyrics(pic, lang):
    pic.add(document(60, 34, 470, 230), document(420, 62, 360, 206, 2), '<rect x="110" y="140" width="620" height="92" rx="24" fill="#100f18" fill-opacity=".8"/>',
            sung(pic, 420, (202, 198)[lang], (46, 33)[lang], ("zh", "en")[lang], SONGS["startrail"][2], outline=True))


def highlight_sound(pic, lang):
    """An equalizer curve that settles into shape, with ten bands."""
    accent = SONGS["daylight-route"][2]
    gains = (.62, .78, .7, .5, .38, .34, .44, .6, .74, .68)
    xs = [96 + i * 72 for i in range(10)]
    ys = [246 - g * 200 for g in gains]
    curve = f"M{xs[0]} {ys[0]:.0f}" + "".join(f"C{xs[i] + 36} {ys[i]:.0f} {xs[i + 1] - 36} {ys[i + 1]:.0f} {xs[i + 1]} {ys[i + 1]:.0f}" for i in range(9))
    pic.defs.append(f'<linearGradient id="fill" x1="0" y1="0" x2="0" y2="1"><stop stop-color="{accent}" stop-opacity=".45"/><stop offset="1" stop-color="{accent}" stop-opacity="0"/></linearGradient>')
    pic.style(".curve{transform-box:fill-box;transform-origin:bottom;animation:breathe 3.2s ease-in-out infinite alternate}@keyframes breathe{from{transform:scaleY(.72)}to{transform:scaleY(1)}}")
    pic.add("".join(f'<path d="M{x} 40V256" stroke="#fff" stroke-opacity=".1" stroke-width="3" stroke-linecap="round"/>' for x in xs),
            f'<g class="curve"><path d="{curve}L{xs[-1]} 256L{xs[0]} 256Z" fill="url(#fill)"/><path d="{curve}" fill="none" stroke="{accent}" stroke-width="6" stroke-linecap="round"/>'
            + "".join(f'<circle cx="{x}" cy="{y:.0f}" r="10" fill="#fff"/>' for x, y in zip(xs, ys)) + "</g>")


def highlight_together(pic, lang):
    change_song(pic, 7)
    songs = ("startrail", "daylight-route")
    pic.add('<path class="wave" d="M350 136H640" fill="none" stroke="#c9b6ff" stroke-width="6" stroke-linecap="round"/>',
            '<path class="wave back" d="M350 162H640" fill="none" stroke="#8fc8ff" stroke-width="6" stroke-linecap="round"/>',
            f'<g class="float"><path transform="translate(490 154) scale(.56)" d="{CLOUD}" fill="url(#cloud)" stroke="#b9a8f5" stroke-opacity=".7" stroke-width="5"/>',
            '<path d="M472 170V132L520 122V160" fill="none" stroke="#fff" stroke-width="7" stroke-linejoin="round"/><circle cx="462" cy="170" r="11" fill="#fff"/><circle cx="510" cy="160" r="11" fill="#fff"/></g>',
            laptop(pic, 66, 62, 262, songs, titled=False), phone(pic, 656, 46, 130, 208, songs, titled=False), controls(721, 214, scale=.62))


def highlight_sync(pic, lang):
    red, outline = "#ff6b7f", 'stroke="#fff" stroke-width="1.8"'
    pic.style(".grow{transform:scaleX(.42)}.wave{stroke-dasharray:2 16;animation:run 1.1s linear infinite}@keyframes run{to{stroke-dashoffset:-18}}",
              ".go{opacity:0;animation:go 6s ease-in-out infinite}@keyframes go{0%,12%{opacity:0;transform:translateX(0)}15%{opacity:1}30%{opacity:1;transform:translateX(90px)}"
              "33%,42%{opacity:0;transform:translateX(90px)}43%{opacity:0;transform:translateX(220px)}46%{opacity:1}61%{opacity:1;transform:translateX(310px)}64%,100%{opacity:0;transform:translateX(310px)}}")
    appear(pic, 6, (("p", 6), ("b", 31), ("d", 63)))
    pic.add('<path class="wave" d="M350 150H640" fill="none" stroke="#8fc8ff" stroke-width="6" stroke-linecap="round"/>',
            laptop(pic, 66, 62, 262, ("paper-planets",), titled=False), heart(300, 88, 1.05, "none", outline), f'<g class="hp">{heart(300, 88, 1.05, red)}</g>',
            f'<g transform="translate(500 146) scale(1.35)"><path d="M-52 -30h36l12 14h56a8 8 0 0 1 8 8v40a8 8 0 0 1-8 8h-104a8 8 0 0 1-8-8v-54a8 8 0 0 1 8-8z" fill="#8fc8ff"/></g>',
            heart(500, 158, 1.7, "none", 'stroke="#1c2b40" stroke-width="1.6"'), f'<g class="hb">{heart(500, 158, 1.7, red)}</g>',
            phone(pic, 656, 46, 130, 208, ("paper-planets",), titled=False), heart(721, 214, 1.5, "none", outline), f'<g class="hd">{heart(721, 214, 1.5, red)}</g>',
            f'<g class="go move"><circle cx="350" cy="150" r="20" fill="{red}" fill-opacity=".3"/>{heart(350, 152, 1.1, red)}</g>')


def main(covers):
    violet, teal, amber, blue = "#7a63c9", "#2f8f8a", "#a8742e", "#3d78a8"
    wordless = {highlight_sound: "highlight-sound", highlight_together: "highlight-together", highlight_sync: "highlight-sync"}
    for draw, size, glow in ((sources, (1600, 580), violet), (desktop_lyrics, (1600, 620), violet), (cloud, (1600, 620), violet),
                             (lan, (1600, 840), teal), (sync, (1600, 590), amber), (highlight_lyrics, (840, 299), violet),
                             (highlight_desktop_lyrics, (840, 299), violet)):
        for index, lang in enumerate(("zh", "en")):
            pic = Picture(*size, covers, glow, index)
            draw(pic, index)
            name = {"cloud": "together-cloud", "lan": "together-lan"}.get(draw.__name__, draw.__name__.replace("_", "-"))
            pic.save(f"{name}-{lang}")
    for (draw, name), glow in zip(wordless.items(), (blue, violet, amber)):
        pic = Picture(840, 299, covers, glow)
        draw(pic, 0)
        pic.save(name)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(Path(sys.argv[1]))
