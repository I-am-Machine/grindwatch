# Renders the game client's window font, Tahoma 12 px as GDI draws it without antialiasing, into
# the glyph table assets/tahoma12.txt that src/uifont.rs embeds (the merchant in a vending window's
# title bar, the stores' titles in the Shop Search). To make the table again, on Windows (it draws
# with GDI through System.Drawing, as the client does):
#   powershell -ExecutionPolicy Bypass -File tools/tahoma12.ps1 -Out assets/tahoma12.txt
# Other faces or sizes: -Face "Tahoma" -Height -12 (a negative height is the character height in
# pixels without internal leading, as the client asks for it).
#
param([string]$Out, [string]$Face = "Tahoma", [int]$Height = -12)
# Renders every printable character of the client's UI font (Tahoma 12 px, GDI, no antialiasing) on
# its own and writes one line per character: code point, advance, ABC widths, ink box relative to the
# pen position and the cell top, and the ink rows ('#' ink, '.' none). Header lines give the font
# metrics (cell height, ascent) and a whole-string check.
Add-Type -AssemblyName System.Drawing
$src = @"
using System; using System.Runtime.InteropServices; using System.Text;
[StructLayout(LayoutKind.Sequential)] public struct ABC { public int a; public uint b; public int c; }
[StructLayout(LayoutKind.Sequential)] public struct SIZE { public int cx; public int cy; }
[StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct TEXTMETRICW {
  public int tmHeight; public int tmAscent; public int tmDescent; public int tmInternalLeading; public int tmExternalLeading;
  public int tmAveCharWidth; public int tmMaxCharWidth; public int tmWeight; public int tmOverhang; public int tmDigitizedAspectX; public int tmDigitizedAspectY;
  public char tmFirstChar; public char tmLastChar; public char tmDefaultChar; public char tmBreakChar; public byte tmItalic; public byte tmUnderlined; public byte tmStruckOut; public byte tmPitchAndFamily; public byte tmCharSet; }
public class G {
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr CreateFontW(int h,int w,int e,int o,int weight,uint it,uint ul,uint so,uint cs,uint op,uint cp,uint q,uint pf,string face);
 [DllImport("gdi32.dll")] public static extern IntPtr SelectObject(IntPtr dc, IntPtr o);
 [DllImport("gdi32.dll")] public static extern bool DeleteObject(IntPtr o);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern bool TextOutW(IntPtr dc,int x,int y,string s,int c);
 [DllImport("gdi32.dll")] public static extern int SetBkMode(IntPtr dc,int m);
 [DllImport("gdi32.dll")] public static extern uint SetTextColor(IntPtr dc,uint c);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern bool GetCharABCWidthsW(IntPtr dc,uint first,uint last,[Out] ABC[] abc);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern bool GetCharWidth32W(IntPtr dc,uint first,uint last,[Out] int[] w);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern bool GetTextExtentPoint32W(IntPtr dc,string s,int c,out SIZE sz);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern bool GetTextMetricsW(IntPtr dc,out TEXTMETRICW tm);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern int GetTextFaceW(IntPtr dc,int n,StringBuilder sb);
 [DllImport("gdi32.dll", CharSet=CharSet.Unicode)] public static extern uint GetGlyphIndicesW(IntPtr dc,string s,int c,[Out] ushort[] gi,uint fl);
}
"@
Add-Type -TypeDefinition $src

$W = 48; $H = 24; $PEN = 12; $TOP = 2
$bmp = New-Object System.Drawing.Bitmap($W, $H)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$font = [G]::CreateFontW($Height, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 3, 0, $Face)
$old = [G]::SelectObject($hdc, $font)
[void][G]::SetBkMode($hdc, 1); [void][G]::SetTextColor($hdc, 0)
$sb = New-Object System.Text.StringBuilder 64; [void][G]::GetTextFaceW($hdc, 64, $sb)
$tm = New-Object TEXTMETRICW; [void][G]::GetTextMetricsW($hdc, [ref]$tm)
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# font $($sb.ToString()) height $Height : cell $($tm.tmHeight) ascent $($tm.tmAscent) descent $($tm.tmDescent) avg $($tm.tmAveCharWidth) max $($tm.tmMaxCharWidth)")
$lines.Add("# code advance A B C | x0 y0 w h (ink box: x0 from the pen, y0 from the cell top) | rows")

$codes = @()
foreach ($c in 0x20..0x7E) { $codes += $c }
foreach ($c in 0xA0..0xFF) { $codes += $c }
foreach ($c in @(0x20AC, 0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026, 0x0152, 0x0153, 0x0160, 0x0161, 0x0178, 0x017D, 0x017E, 0x2122, 0x2190, 0x2191, 0x2192, 0x2193, 0x2665, 0x2605, 0x2606)) { $codes += $c }

$gi = [uint16[]]::new(1)
foreach ($code in $codes) {
  $s = [string][char]$code
  [void][G]::GetGlyphIndicesW($hdc, $s, 1, $gi, 1)
  if ($gi[0] -eq 0xFFFF) { continue }  # no glyph in the font
  $abc = [ABC[]]::new(1); [void][G]::GetCharABCWidthsW($hdc, $code, $code, $abc)
  $wd = [int[]]::new(1); [void][G]::GetCharWidth32W($hdc, $code, $code, $wd)
  # clear and draw
  $g.ReleaseHdc($hdc); $g.Clear([System.Drawing.Color]::White); $hdc = $g.GetHdc()
  [void][G]::SelectObject($hdc, $font); [void][G]::SetBkMode($hdc, 1); [void][G]::SetTextColor($hdc, 0)
  [void][G]::TextOutW($hdc, $PEN, $TOP, $s, 1)
  $g.ReleaseHdc($hdc)
  $x0 = 999; $x1 = -1; $y0 = 999; $y1 = -1
  for ($y = 0; $y -lt $H; $y++) { for ($x = 0; $x -lt $W; $x++) { if ($bmp.GetPixel($x, $y).R -lt 128) { if ($x -lt $x0) { $x0 = $x }; if ($x -gt $x1) { $x1 = $x }; if ($y -lt $y0) { $y0 = $y }; if ($y -gt $y1) { $y1 = $y } } } }
  $hdc = $g.GetHdc()
  if ($x1 -lt 0) { $lines.Add(("{0:X4} {1} {2} {3} {4} | 0 0 0 0 |" -f $code, $wd[0], $abc[0].a, $abc[0].b, $abc[0].c)); continue }
  $rows = @()
  for ($y = $y0; $y -le $y1; $y++) { $r = ""; for ($x = $x0; $x -le $x1; $x++) { if ($bmp.GetPixel($x, $y).R -lt 128) { $r += "#" } else { $r += "." } }; $rows += $r }
  $lines.Add(("{0:X4} {1} {2} {3} {4} | {5} {6} {7} {8} | {9}" -f $code, $wd[0], $abc[0].a, $abc[0].b, $abc[0].c, ($x0 - $PEN), ($y0 - $TOP), ($x1 - $x0 + 1), ($y1 - $y0 + 1), ($rows -join "/")))
}
[void][G]::SelectObject($hdc, $old); [void][G]::DeleteObject($font)
$g.ReleaseHdc($hdc); $g.Dispose(); $bmp.Dispose()
[System.IO.File]::WriteAllLines($Out, $lines, (New-Object System.Text.UTF8Encoding $false))
"wrote $($lines.Count) lines to $Out"
