"""Keep all icons and the UI's fill/weight variations in an uncompressed font.

Run with `uv run --with fonttools==4.69.1 python scripts/prepare-icon-font.py source.ttf`.
The input is the upstream Material Symbols Rounded variable font.
"""

import argparse
from pathlib import Path

from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('source', type=Path)
parser.add_argument(
    '--output', type=Path,
    default=Path(__file__).resolve().parent.parent / 'public/fonts/MaterialSymbolsRounded.ttf',
)
args = parser.parse_args()
font = TTFont(args.source, recalcTimestamp=False)
glyphs = font.getGlyphOrder()
cmap = font.getBestCmap().copy()
# Both values match the Material Symbols declarations in global.scss.
font = instantiateVariableFont(font, {'GRAD': 0, 'opsz': 24}, inplace=True)
assert font.getGlyphOrder() == glyphs
assert font.getBestCmap() == cmap
assert {axis.axisTag for axis in font['fvar'].axes} == {'FILL', 'wght'}
font['name'].setName(
    'Modified by NeriPlayer: GRAD fixed at 0 and opsz fixed at 24; all icons and FILL/wght variations retained.',
    10, 3, 1, 0x409,
)
font.flavor = None
font.save(args.output)
