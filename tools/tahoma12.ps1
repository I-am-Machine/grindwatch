# Renders the game client's window font, Tahoma 12 px as GDI draws it without antialiasing, into
# the glyph table assets/tahoma12.txt that src/uifont.rs embeds (the merchant in a vending window's
# title bar, the stores' titles in the Shop Search). To make the table again, on Windows (it draws
# with GDI, as the client does):
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/tahoma12.txt
# Other faces or sizes: -Face "Tahoma" -Height -12 (a negative height is the character height in
# pixels without internal leading, as the client asks for it), -Weight 700 for bold.
#
# The bold font of the character's line over the HP bar ("Lv.52 Name", white with a black outline),
# Tahoma Bold at -13, for the characters a name may have (src/uifont.rs `name_char`) and nothing
# from a second font:
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/tahomabold13.txt -Height -13 -Weight 700 -Only "0020-007E,00A0-017F,0192,02C6,02DC,2013-2014,2018-201A,201C-201E,2020-2022,2026,2030,2039-203A,20AC,2122" -NoFallback
#
# The status window (Alt+A): its labels in Arial Bold at -11, its numbers in Arial at -11:
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/arialbold11.txt -Face "Arial" -Height -11 -Weight 700 -Only "0020,0041-005A,0061-007A" -NoFallback
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/arial11.txt -Face "Arial" -Height -11 -Only "0020,002B,0030-0039" -NoFallback
#
# The rows of the Basic Information window below the job ("Base Lv. 64"), Arial at -11 too:
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/arial11text.txt -Face "Arial" -Height -11 -Only "0020-007E" -NoFallback
#
# The numbers inside its HP and SP bars ("823 / 1980"), Arial at -10:
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/arial10.txt -Face "Arial" -Height -10 -Only "0020,002F,0030-0039" -NoFallback
#
# Two parts:
# 1. Every character Tahoma has a glyph for (its cmap, GetFontUnicodeRanges), drawn in Tahoma:
#    ASCII, Latin-1, Latin Extended-A/B and Additional, IPA, Greek, Cyrillic, Armenian, Georgian,
#    Thai, punctuation, currency, arrows and the symbols it has.
# 2. Characters Tahoma lacks, as the client draws them: not from Tahoma's GDI font linking (that
#    gives a star of 5 x 7 pixels and advance 8 from MS UI Gothic), but from a second font. The
#    sign "<star>Silk" in grindwatch-data/fixtures/market/12716_panel.png has a star of 7 x 8
#    pixels in cell rows 4 to 11, its ink 2 columns after its pen and the "S" 10 columns after the
#    pen; GDI draws that for a face that is not installed here ("Gulim", whichever charset), and
#    for Segoe UI, Lucida Sans Unicode or Microsoft Sans Serif alike (they fall back to Segoe UI
#    Symbol for it). Which face the client asks for is not known (its exe is packed), so a
#    character goes in only where every one of those faces (-Fallback) draws it pixel for pixel
#    alike: the stars, hearts and other symbols, Hangul (Malgun Gothic for all of them), but no kana
#    and no Han ideographs, whose glyph depends on the charset asked for. A glyph that is the empty
#    box of a missing character is left out.
#
# Left out of both: control and format characters, marks drawn over the glyph before them, private
# use, separators other than the space, the scripts written right to left (see Skip), and glyphs
# src/uifont.rs cannot read (see Readable). The counts are printed at the end.
#
# The Han ideographs on their own (-Han), into assets/tahoma12han.txt:
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/tahoma12han.txt -Han
# The client drew a merchant's name of three of them (U+6068 U+65E0 U+6DAF) pixel for pixel as
# Tahoma's GDI font linking draws them, which is the glyph of MS UI Gothic (SHIFTJIS), 11 x 11 in
# cell rows 2 to 12 with an advance of 12 (grindwatch-data/fixtures/market/1108-2223320-w0_panel.png,
# 8.11.2026); Gulim, SimSun, Microsoft YaHei and MingLiU draw them otherwise. A Han ideograph goes
# in where MS UI Gothic has it and the linking draws it exactly so (where the linking takes it from
# another font, a client may draw it otherwise). Run it where MS UI Gothic is Tahoma's first
# linked font (Windows' default).
#
param([string]$Out, [string]$Face = "Tahoma", [int]$Height = -12, [int]$Weight = 400, [string]$Only = "", [switch]$NoFallback, [switch]$Han, [string[]]$Fallback = @("Gulim:1", "Gulim:129", "Segoe UI:1", "Lucida Sans Unicode:1", "Microsoft Sans Serif:1"))
Add-Type -AssemblyName System.Drawing
$src = @"
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
using System.Drawing; using System.Drawing.Imaging;
public class TahomaTable {
 [StructLayout(LayoutKind.Sequential)] public struct ABC { public int a; public uint b; public int c; }
 [StructLayout(LayoutKind.Sequential)] public struct SIZE { public int cx; public int cy; }
 [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct TEXTMETRICW {
   public int tmHeight; public int tmAscent; public int tmDescent; public int tmInternalLeading; public int tmExternalLeading;
   public int tmAveCharWidth; public int tmMaxCharWidth; public int tmWeight; public int tmOverhang; public int tmDigitizedAspectX; public int tmDigitizedAspectY;
   public char tmFirstChar; public char tmLastChar; public char tmDefaultChar; public char tmBreakChar; public byte tmItalic; public byte tmUnderlined; public byte tmStruckOut; public byte tmPitchAndFamily; public byte tmCharSet; }
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern IntPtr CreateFontW(int h,int w,int e,int o,int weight,uint it,uint ul,uint so,uint cs,uint op,uint cp,uint q,uint pf,string face);
 [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr dc, IntPtr o);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern bool TextOutW(IntPtr dc,int x,int y,string s,int c);
 [DllImport("gdi32.dll")] static extern int SetBkMode(IntPtr dc,int m);
 [DllImport("gdi32.dll")] static extern uint SetTextColor(IntPtr dc,uint c);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern bool GetCharABCWidthsW(IntPtr dc,uint first,uint last,[Out] ABC[] abc);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern bool GetTextExtentPoint32W(IntPtr dc,string s,int c,out SIZE sz);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern bool GetTextMetricsW(IntPtr dc,out TEXTMETRICW tm);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern int GetTextFaceW(IntPtr dc,int n,StringBuilder sb);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] static extern uint GetGlyphIndicesW(IntPtr dc,string s,int c,[Out] ushort[] gi,uint fl);
 [DllImport("gdi32.dll")] static extern uint GetFontUnicodeRanges(IntPtr dc, IntPtr gs);

 // The canvas: the pen 16 columns in, the cell top 8 rows down, so that ink left of the pen and
 // above or below the cell is seen too.
 const int W = 72, H = 32, PEN = 16, TOP = 8;
 Bitmap bmp = new Bitmap(W, H, PixelFormat.Format32bppRgb);
 Graphics g;
 IntPtr font;
 public string FaceName; public TEXTMETRICW Tm;

 public TahomaTable(string face, int height, uint charset, int weight) {
   g = Graphics.FromImage(bmp);
   font = CreateFontW(height, 0, 0, 0, weight, 0, 0, 0, charset, 0, 0, 3 /* NONANTIALIASED_QUALITY */, 0, face);
   IntPtr dc = g.GetHdc(); IntPtr old = SelectObject(dc, font);
   var sb = new StringBuilder(64); GetTextFaceW(dc, 64, sb); FaceName = sb.ToString();
   GetTextMetricsW(dc, out Tm);
   SelectObject(dc, old); g.ReleaseHdc(dc);
 }

 // The code points the font has glyphs for (GetFontUnicodeRanges' GLYPHSET).
 public List<int> Cmap() {
   var list = new List<int>();
   IntPtr dc = g.GetHdc(); IntPtr old = SelectObject(dc, font);
   uint size = GetFontUnicodeRanges(dc, IntPtr.Zero);
   IntPtr gs = Marshal.AllocHGlobal((int)size);
   GetFontUnicodeRanges(dc, gs);
   int n = Marshal.ReadInt32(gs, 12);
   for (int i = 0; i < n; i++) {
     int lo = (ushort)Marshal.ReadInt16(gs, 16 + i * 4), cnt = (ushort)Marshal.ReadInt16(gs, 18 + i * 4);
     for (int c = lo; c < lo + cnt; c++) list.Add(c);
   }
   Marshal.FreeHGlobal(gs);
   SelectObject(dc, old); g.ReleaseHdc(dc);
   return list;
 }

 // One character drawn on its own at (PEN, TOP), black on white: "advance A B C | x0 y0 w h |
 // rows" with the ink box from the pen and the cell top; ABC from the font where it has the glyph,
 // else from the ink (A = x0, B = w, C = the rest of the advance).
 public string Line(int code) {
   string s = ((char)code).ToString();
   g.Clear(Color.White);
   IntPtr dc = g.GetHdc(); IntPtr old = SelectObject(dc, font);
   SetBkMode(dc, 1); SetTextColor(dc, 0);
   SIZE sz; GetTextExtentPoint32W(dc, s, 1, out sz);
   var gi = new ushort[1]; GetGlyphIndicesW(dc, s, 1, gi, 1 /* GGI_MARK_NONEXISTING_GLYPHS */);
   var abc = new ABC[1]; bool own = gi[0] != 0xFFFF && GetCharABCWidthsW(dc, (uint)code, (uint)code, abc);
   TextOutW(dc, PEN, TOP, s, 1);
   SelectObject(dc, old); g.ReleaseHdc(dc);
   var data = bmp.LockBits(new Rectangle(0, 0, W, H), ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
   var px = new int[W * H]; Marshal.Copy(data.Scan0, px, 0, W * H); bmp.UnlockBits(data);
   int x0 = 999, x1 = -1, y0 = 999, y1 = -1;
   for (int y = 0; y < H; y++) for (int x = 0; x < W; x++) if (((px[y * W + x] >> 16) & 0xFF) < 128) { if (x < x0) x0 = x; if (x > x1) x1 = x; if (y < y0) y0 = y; if (y > y1) y1 = y; }
   if (x1 < 0) return string.Format("{0} {1} {2} {3} | 0 0 0 0 |", sz.cx, own ? abc[0].a : 0, own ? abc[0].b : 0, own ? abc[0].c : sz.cx);
   var rows = new StringBuilder();
   for (int y = y0; y <= y1; y++) { if (y > y0) rows.Append('/'); for (int x = x0; x <= x1; x++) rows.Append(((px[y * W + x] >> 16) & 0xFF) < 128 ? '#' : '.'); }
   int w = x1 - x0 + 1;
   return string.Format("{0} {1} {2} {3} | {4} {5} {6} {7} | {8}", sz.cx, own ? abc[0].a : x0 - PEN, own ? (int)abc[0].b : w, own ? abc[0].c : sz.cx - (x0 - PEN) - w, x0 - PEN, y0 - TOP, w, y1 - y0 + 1, rows);
 }
}
"@
Add-Type -TypeDefinition $src -ReferencedAssemblies System.Drawing

$main = New-Object TahomaTable($Face, $Height, 1, $Weight)
$tm = $main.Tm
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# font $($main.FaceName) height $Height weight $Weight : cell $($tm.tmHeight) ascent $($tm.tmAscent) descent $($tm.tmDescent) avg $($tm.tmAveCharWidth) max $($tm.tmMaxCharWidth)")
$lines.Add("# code advance A B C | x0 y0 w h (ink box: x0 from the pen, y0 from the cell top) | rows")

# Characters that are no glyph of their own in a name: controls, format characters, marks drawn
# over the glyph before, private use, surrogates, line and paragraph separators, spaces other than
# U+0020. Also the scripts written right to left (Hebrew, Arabic, Syriac, Thaana, N'Ko and their
# presentation forms): drawn so and read glyph by glyph from the left, a name would come out
# reversed.
function Skip([int]$code) {
  if ($code -eq 0x20) { return $false }
  if (($code -ge 0x0590 -and $code -le 0x08FF) -or ($code -ge 0xFB1D -and $code -le 0xFDFF) -or ($code -ge 0xFE70 -and $code -le 0xFEFF)) { return $true }
  $cat = [System.Globalization.CharUnicodeInfo]::GetUnicodeCategory([char]$code)
  return @("Control", "Format", "NonSpacingMark", "EnclosingMark", "PrivateUse", "Surrogate", "LineSeparator", "ParagraphSeparator", "SpaceSeparator", "OtherNotAssigned") -contains $cat.ToString()
}

# Whether src/uifont.rs can read a glyph so drawn: it moves the pen on (one without an advance of
# its own draws over the next glyph), its ink reaches at most 2 columns left of the pen and 2 past
# its advance, and it stays inside the rows of the cell (the reader looks at those only).
$script:left = @{}
function Readable([string]$line) {
  $parts = $line -split " [|] "
  $adv = [int](($parts[0] -split " ")[0])
  $b = @($parts[1].Trim(" |") -split " " | ForEach-Object { [int]$_ })
  $why = $null
  if ($adv -lt 1) { $why = "no advance" }
  elseif ($b[2] -gt 0 -and ($b[0] -lt -2 -or $b[0] + $b[2] -gt $adv + 2)) { $why = "ink too far beside the advance" }
  elseif ($b[2] -gt 0 -and ($b[1] -lt 0 -or $b[1] + $b[3] -gt $main.Tm.tmHeight)) { $why = "ink outside the cell" }
  if ($why) { $script:left[$why] = 1 + [int]$script:left[$why]; return $false }
  return $true
}

# -Han: the Han ideographs alone (see the head of this file).
if ($Han) {
  $gothic = New-Object TahomaTable("MS UI Gothic", $Height, 128, $Weight)
  $inGothic = New-Object System.Collections.Generic.HashSet[int]
  foreach ($c in $gothic.Cmap()) { [void]$inGothic.Add($c) }
  $lines.Add("# Han ideographs as Tahoma's GDI font linking draws them where that is the glyph of $($gothic.FaceName) (see tools/tahoma12.ps1 -Han).")
  # The drawing alone: the advance, the ink box but its top and the rows (A, B and C come from the
  # font where it has the glyph, from the ink where Tahoma lacks it; the linking puts the glyph on
  # Tahoma's baseline, 2 rows lower than in MS UI Gothic's own cell).
  function Ink([string]$l) { $p = $l -split " [|] "; $b = $p[1] -split " "; return (($p[0] -split " ")[0]) + " | " + $b[0] + " " + $b[2] + " " + $b[3] + " | " + $p[2] }
  $taken = 0; $differ = 0
  for ($code = 0x4E00; $code -le 0x9FFF; $code++) {
    if (-not $inGothic.Contains($code) -or (Skip $code)) { continue }
    $l = $main.Line($code)
    if ($l.EndsWith("| 0 0 0 0 |") -or (Ink $l) -ne (Ink ($gothic.Line($code)))) { $differ++; continue }
    if (Readable $l) { $lines.Add(("{0:X4} {1}" -f $code, $l)); $taken++ }
  }
  [System.IO.File]::WriteAllLines($Out, $lines, (New-Object System.Text.UTF8Encoding $false))
  "wrote $($lines.Count) lines to ${Out}: $taken Han ideographs as $($gothic.FaceName) draws them, $differ drawn otherwise or not at all"
  foreach ($k in $script:left.Keys) { "left out ($k): $($script:left[$k])" }
  return
}

# -Only "0020-007E,00A0-017F,20AC": the code points to take, in hex, single or as ranges.
$wanted = $null
if ($Only) {
  $wanted = New-Object System.Collections.Generic.HashSet[int]
  foreach ($r in $Only -split ",") {
    $ends = @($r.Trim() -split "-" | ForEach-Object { [Convert]::ToInt32($_, 16) })
    for ($c = $ends[0]; $c -le $ends[-1]; $c++) { [void]$wanted.Add($c) }
  }
}
$have = New-Object System.Collections.Generic.HashSet[int]
foreach ($code in $main.Cmap()) {
  if ($code -gt 0xFFFF -or (Skip $code) -or ($wanted -and -not $wanted.Contains($code))) { continue }
  [void]$have.Add($code)
  $l = $main.Line($code)
  if (Readable $l) { $lines.Add(("{0:X4} {1}" -f $code, $l)) }
}
$tahoma = $lines.Count - 2

# Part 2 (unless -NoFallback): the characters Tahoma lacks, where every fallback face draws them
# alike.
if ($NoFallback) { [System.IO.File]::WriteAllLines($Out, $lines, (New-Object System.Text.UTF8Encoding $false)); "wrote $($lines.Count) lines to ${Out}: $tahoma from $($main.FaceName)"; foreach ($k in $script:left.Keys) { "left out ($k): $($script:left[$k])" }; return }
$faces = @(); foreach ($f in $Fallback) { $name, $cs = $f -split ":"; $faces += New-Object TahomaTable($name, $Height, [uint32]$cs, $Weight) }
$lines.Add("# Characters Tahoma lacks, as the client draws them from a second font (see tools/tahoma12.ps1): the glyph")
$lines.Add("# GDI draws alike for every one of: $(($faces | ForEach-Object { $_.FaceName }) -join ', ') (asked for as $($Fallback -join ', ')).")
$blocks = @(
  @(0x2000, 0x2BFF),  # punctuation, super- and subscripts, currency, letterlike, number forms, arrows, maths, technical, enclosed, boxes, shapes, symbols, dingbats
  @(0x3000, 0x303F),  # CJK symbols and punctuation
  @(0x3040, 0x30FF),  # kana
  @(0x3130, 0x318F),  # Hangul compatibility jamo
  @(0x3200, 0x33FF),  # enclosed CJK letters, CJK compatibility
  @(0x4E00, 0x9FFF),  # Han ideographs
  @(0xAC00, 0xD7A3),  # Hangul syllables
  @(0xFF01, 0xFFEE)   # half- and fullwidth forms
)
# The empty box of a missing glyph, per face, from a code point nothing has.
$missing = @($faces | ForEach-Object { $_.Line(0x0378) })
$alike = 0; $differ = 0
foreach ($b in $blocks) {
  for ($code = $b[0]; $code -le $b[1]; $code++) {
    if ($have.Contains($code) -or (Skip $code)) { continue }
    $first = $null; $same = $true
    for ($i = 0; $i -lt $faces.Count; $i++) {
      $l = $faces[$i].Line($code)
      if ($l -eq $missing[$i] -or $l.EndsWith("| 0 0 0 0 |")) { $same = $false; break }
      if ($null -eq $first) { $first = $l } elseif ($l -ne $first) { $same = $false; $differ++; break }
    }
    if ($same -and (Readable $first)) { $lines.Add(("{0:X4} {1}" -f $code, $first)); $alike++ }
  }
}
[System.IO.File]::WriteAllLines($Out, $lines, (New-Object System.Text.UTF8Encoding $false))
"wrote $($lines.Count) lines to ${Out}: $tahoma from $($main.FaceName), $alike drawn alike by the fallback faces, $differ drawn differently by them"
foreach ($k in $script:left.Keys) { "left out ($k): $($script:left[$k])" }
