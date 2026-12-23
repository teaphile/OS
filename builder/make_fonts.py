"""Subset the UI fonts (OFL-1.1) and icon font (Apache-2.0) into rootfs-overlay/usr/share/fonts. Outputs are committed;
re-run only when the icon list changes. Usage: make_fonts.py <dir with unpacked npm packages> <out>"""
import sys, re
from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
S, O = sys.argv[1:3]
LATIN = "U+0020-007E,U+00A0-024F,U+0370-03FF,U+0400-045F,U+2010-2027,U+2030-203A,U+20AC,U+20B9,U+2122,U+2190-2193,U+2212,U+2248,U+2260,U+2264,U+2265,U+00B0,U+FFFD"
def sub(src, dst, u, **kw):
    o = subset.Options(); o.layout_features = ["kern"]; o.hinting = False; o.notdef_outline = True
    f = subset.load_font(src, o); s = subset.Subsetter(o); s.populate(unicodes=subset.parse_unicodes(u)); s.subset(f); f.save(f"{O}/{dst}")
for w, n in (("400Regular", "Regular"), ("500Medium", "Medium"), ("600SemiBold", "SemiBold"), ("700Bold", "Bold")): sub(f"{S}/inter/{w}/Inter_{w}.ttf", f"Inter-{n}.ttf", LATIN)
for w, n in (("400Regular", "Regular"), ("700Bold", "Bold")): sub(f"{S}/jetbrains-mono/{w}/JetBrainsMono_{w}.ttf", f"JetBrainsMono-{n}.ttf", LATIN + ",U+2500-259F,U+25A0-25FF,U+2713-2717")
ICONS = """search wifi wifi_off lan bluetooth bluetooth_disabled airplanemode_active nightlight volume_up volume_down volume_off brightness_6 battery_full
battery_5_bar battery_3_bar battery_1_bar battery_charging_full power_settings_new restart_alt bedtime lock logout terminal settings folder description calculate
apps close remove add check chevron_left chevron_right play_arrow pause skip_next skip_previous music_note notifications notifications_off calendar_month bolt balance eco
memory developer_board hard_drive thermostat monitor palette keyboard history undo info warning package_2 deployed_code wallpaper dashboard schedule person
arrow_forward tune language code display_settings speed update home image public delete refresh select_window widgets mouse cable""".split()
f = TTFont(f"{S}/material-symbols/material-symbols-rounded.woff2"); f.flavor = None
f = instancer.instantiateVariableFont(f, {"FILL": 1, "wght": 500, "GRAD": 0, "opsz": 24})
f.save("/tmp/ms.ttf"); f = TTFont("/tmp/ms.ttf"); cm = f.getBestCmap(); rev = {}
for c, g in cm.items(): rev.setdefault(g, c)
order = {n: g for n, g in ((n, n) for n in f.getGlyphOrder())}
names = {}
css = open(f"{S}/material-symbols/index.d.ts").read() if False else ""
# Icon name -> codepoint via the ligature table (names are ligatures of a-z0-9_).
inv = {g: chr(c) for c, g in cm.items() if c < 128}
for lk in f["GSUB"].table.LookupList.Lookup:
    for st in lk.SubTable:
        st = getattr(st, "ExtSubTable", st)
        if hasattr(st, "ligatures"):
            for first, ls in st.ligatures.items():
                for l in ls:
                    try: names["".join(inv[x] for x in [first] + l.Component)] = l.LigGlyph
                    except KeyError: pass
miss = [i for i in ICONS if i not in names]; print("missing icons:", miss)
pts = {i: rev.get(names[i]) for i in ICONS if i in names}
bad = [i for i, c in pts.items() if c is None]; print("no codepoint:", bad)
pts = {i: c for i, c in pts.items() if c}
sub("/tmp/ms.ttf", "MaterialSymbols.ttf", ",".join(f"U+{c:04X}" for c in pts.values()))
print("\n".join(f'pub const {i.upper()}: char = \'\\u{{{c:X}}}\';' for i, c in sorted(pts.items())), file=open("/tmp/icons.rs", "w"))
