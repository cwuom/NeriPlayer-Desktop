// 浏览器预览用的样例封面：几种构图配几组颜色，明暗和冷暖都有，看配色和留白时比纯色块可靠

type Palette = readonly [background: string, main: string, accent: string, light: string]

const PALETTES: Palette[] = [
  ['#1d2b53', '#ff6b4a', '#ffd166', '#fff1d6'], ['#f3e4cf', '#d9593d', '#23395b', '#f7b267'],
  ['#0f3d3e', '#e2dcc8', '#f1a208', '#63b4a5'], ['#2b1b3d', '#e94f88', '#7b5cff', '#ffd6e8'],
  ['#dfe8ef', '#2f5d8a', '#f2545b', '#a9c5db'], ['#11131a', '#d8d4cc', '#8a93a6', '#ffffff'],
  ['#ffd9c7', '#7a3e65', '#f08a5d', '#fff3ea'], ['#20402b', '#d8e36c', '#8fbf6b', '#f4f7dc'],
  ['#4a1420', '#f3b61f', '#c8553d', '#ffe8c2'],
]

type Motif = (palette: Palette) => string

const MOTIFS: Motif[] = [
  // 落日与海
  ([, main, accent, light]) => `<circle cx="150" cy="120" r="66" fill="${main}"/><path d="M0 168q60-22 120 0t120 0t120 0v132H0z" fill="${accent}"/><path d="M0 206q60-22 120 0t120 0t120 0v94H0z" fill="${light}" opacity=".85"/>`,
  // 同心圆
  ([background, main, accent, light]) => [130, 100, 70, 40, 14].map((r, i) => `<circle cx="96" cy="196" r="${r * 1.25}" fill="${[main, background, accent, background, light][i]}"/>`).join(''),
  // 斜条
  ([, main, accent, light]) => [0, 1, 2, 3].map(i => `<rect x="${-40 + i * 74}" y="-60" width="40" height="440" fill="${[main, accent, light, main][i]}" transform="rotate(28 150 150)"/>`).join(''),
  // 山与月
  ([, main, accent, light]) => `<circle cx="214" cy="80" r="30" fill="${light}"/><path d="M-20 300L96 128l74 108 46-60 104 124z" fill="${main}"/><path d="M-20 300l92-92 64 70 72-52 112 74z" fill="${accent}"/>`,
  // 圆点阵
  ([, main, accent, light]) => Array.from({ length: 16 }, (_, i) => `<circle cx="${48 + i % 4 * 68}" cy="${48 + Math.floor(i / 4) * 68}" r="${10 + (i * 7) % 20}" fill="${[main, accent, light][i % 3]}"/>`).join(''),
  // 半圆拼块
  ([, main, accent, light]) => `<path d="M0 150a75 75 0 01150 0z" fill="${main}"/><path d="M150 150a75 75 0 01150 0z" fill="${accent}"/><path d="M0 300a75 75 0 01150 0z" fill="${light}"/><path d="M150 300V150a150 150 0 01150 150z" fill="${main}"/>`,
  // 极简圆环
  ([, main, , light]) => `<circle cx="150" cy="150" r="74" fill="none" stroke="${main}" stroke-width="20"/><circle cx="202" cy="98" r="15" fill="${light}"/>`,
]

export function sampleCover(index: number): string {
  const palette = PALETTES[index % PALETTES.length]
  const motif = MOTIFS[index % MOTIFS.length]
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="600" height="600" viewBox="0 0 300 300"><rect width="300" height="300" fill="${palette[0]}"/>${motif(palette)}</svg>`
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`
}
