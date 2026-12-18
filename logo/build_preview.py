#!/usr/bin/env python3
"""
Build a single-file HTML preview board (preview.html) from the EnvToys SVGs.
All artwork is inlined, so the file opens directly in a browser with no assets.

Run:  python build_preview.py
"""
import os
import re
import html

HERE = os.path.dirname(os.path.abspath(__file__))
ICONS = os.path.join(HERE, "icons")


def read_svg(name, folder=HERE):
    with open(os.path.join(folder, name), encoding="utf-8") as fh:
        return fh.read()


def inline(svg, css_class=""):
    """Strip prolog/title, return the <svg> tag + inner markup for embedding."""
    svg = re.sub(r"<\?xml[^>]*\?>", "", svg)
    svg = re.sub(r"<title>.*?</title>", "", svg, flags=re.S)
    svg = re.sub(r'^\s+', "", svg)
    if css_class:
        svg = re.sub(r"<svg\b", f'<svg class="{css_class}"', svg, count=1)
    return svg


def svg_file(name, folder=HERE):
    return inline(read_svg(name, folder))


# ---- Load artwork ----
horizontal = svg_file("envtoys-horizontal.svg")
reversed_h = svg_file("envtoys-horizontal-reversed.svg")
stacked = svg_file("envtoys-stacked.svg")
wordmark = svg_file("envtoys-wordmark.svg")
sym_color = svg_file("envtoys-symbol-color.svg")
sym_accent = svg_file("envtoys-symbol-accent.svg")
sym_small = svg_file("envtoys-symbol-small.svg")
sym_16 = svg_file("envtoys-symbol-16px.svg")
app_icon = svg_file("envtoys-app-icon.svg")
sym_black = svg_file("envtoys-symbol-color-black.svg", ICONS)
sym_white = svg_file("envtoys-symbol-color-white.svg", ICONS)

INK = "#1C1B29"
ACCENT = "#7C6CFF"
DARK = "#15141F"
WHITE = "#FFFFFF"

page = f"""<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>EnvToys · 标识预览板</title>
<style>
  :root {{
    --ink: {INK};
    --accent: {ACCENT};
    --dark: {DARK};
    --paper: #f5f6f8;
    --card: #ffffff;
    --line: #e6e8ec;
    --muted: #6b7280;
  }}
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  body {{
    font-family: system-ui, -apple-system, "Segoe UI", Helvetica, Arial, sans-serif;
    background: var(--paper); color: var(--ink); padding: 48px 24px;
    -webkit-font-smoothing: antialiased;
  }}
  .wrap {{ max-width: 1080px; margin: 0 auto; }}
  header {{ margin-bottom: 36px; }}
  header h1 {{ font-size: 30px; font-weight: 700; letter-spacing: -0.02em; }}
  header p {{ margin-top: 8px; color: var(--muted); font-size: 15px; }}
  .grid {{ display: grid; grid-template-columns: repeat(2, 1fr); gap: 24px; }}
  .card {{
    background: var(--card); border: 1px solid var(--line); border-radius: 20px;
    padding: 28px; display: flex; flex-direction: column; gap: 18px;
  }}
  .card.dark {{ background: var(--dark); border-color: var(--dark); }}
  .card h2 {{ font-size: 13px; font-weight: 600; letter-spacing: 0.08em; text-transform: uppercase; color: var(--muted); }}
  .card.dark h2 {{ color: #9aa4b2; }}
  .stage {{ display: flex; align-items: center; justify-content: center; gap: 20px; flex: 1; min-height: 150px; }}
  .stage svg {{ width: 100%; height: auto; }}
  .lockup-stage svg {{ max-width: 420px; }}
  .row {{ display: flex; align-items: center; justify-content: center; gap: 22px; flex-wrap: wrap; }}
  .chip {{ display: flex; flex-direction: column; align-items: center; gap: 10px; }}
  .chip .box {{ width: 96px; height: 96px; border-radius: 18px; display: flex; align-items: center; justify-content: center; }}
  .chip .box.light {{ background: #f0f1f4; }}
  .chip .box.deep {{ background: var(--dark); }}
  .chip .box svg {{ width: 64px; height: 64px; }}
  .chip span {{ font-size: 12px; color: var(--muted); }}
  .ladder {{ display: flex; align-items: flex-end; gap: 28px; justify-content: center; }}
  .ladder .step {{ display: flex; flex-direction: column; align-items: center; gap: 10px; }}
  .ladder .step .box64 {{ width: 64px; height: 64px; }}
  .ladder .step .box32 {{ width: 32px; height: 32px; }}
  .ladder .step .box16 {{ width: 16px; height: 16px; }}
  .ladder .step svg {{ width: 100%; height: 100%; }}
  .ladder .step small {{ font-size: 12px; color: var(--muted); }}
  .swatches {{ display: flex; gap: 18px; flex-wrap: wrap; }}
  .swatch {{ flex: 1; min-width: 150px; border: 1px solid var(--line); border-radius: 16px; overflow: hidden; }}
  .swatch .color {{ height: 84px; }}
  .swatch .meta {{ padding: 14px 16px; }}
  .swatch .meta b {{ font-size: 14px; }}
  .swatch .meta p {{ font-size: 12px; color: var(--muted); margin-top: 4px; }}
  .swatch .meta code {{ font-size: 12px; }}
  .app-icon svg {{ width: 140px; height: 140px; }}
  .full {{ grid-column: 1 / -1; }}
  footer {{ margin-top: 36px; color: var(--muted); font-size: 13px; line-height: 1.8; }}
  footer code {{ background: #eceef1; border-radius: 5px; padding: 1px 5px; }}
</style>
</head>
<body>
<div class="wrap">

  <header>
    <h1>EnvToys · 标识预览板</h1>
    <p>方案 A — 操作台面板：把散落的 Python 环境、包管理、数据库服务收拢进同一个可视化操作台。主色靛紫，字标为转曲矢量路径。</p>
  </header>

  <div class="grid">

    <section class="card">
      <h2>主锁定组合 · 浅色背景</h2>
      <div class="stage lockup-stage">{horizontal}</div>
    </section>

    <section class="card dark">
      <h2>反白组合 · 深色背景</h2>
      <div class="stage lockup-stage">{reversed_h}</div>
    </section>

    <section class="card">
      <h2>符号变体</h2>
      <div class="row">
        <div class="chip"><div class="box light">{sym_color}</div><span>主色 Ink</span></div>
        <div class="chip"><div class="box light">{sym_accent}</div><span>品牌紫 Iris</span></div>
        <div class="chip"><div class="box light">{sym_black}</div><span>单色黑</span></div>
        <div class="chip"><div class="box deep">{sym_white}</div><span>反白白</span></div>
        <div class="chip"><div class="box light">{sym_small}</div><span>小尺寸精简</span></div>
      </div>
    </section>

    <section class="card">
      <h2>尺寸阶梯 · 64 / 32 / 16 px</h2>
      <div class="ladder">
        <div class="step"><div class="box64">{sym_color}</div><small>64 px</small></div>
        <div class="step"><div class="box32">{sym_small}</div><small>32 px</small></div>
        <div class="step"><div class="box16">{sym_16}</div><small>16 px</small></div>
      </div>
    </section>

    <section class="card">
      <h2>竖排组合</h2>
      <div class="stage">{stacked}</div>
    </section>

    <section class="card">
      <h2>应用图标</h2>
      <div class="stage app-icon">{app_icon}</div>
    </section>

    <section class="card full">
      <h2>色彩规范</h2>
      <div class="swatches">
        <div class="swatch">
          <div class="color" style="background:{INK}"></div>
          <div class="meta"><b>Ink 墨紫</b><p>主符号、字标</p><code>{INK}</code></div>
        </div>
        <div class="swatch">
          <div class="color" style="background:{ACCENT}"></div>
          <div class="meta"><b>Iris 靛紫</b><p>品牌强调色、图标标记、状态点缀</p><code>{ACCENT}</code></div>
        </div>
        <div class="swatch">
          <div class="color" style="background:{DARK}"></div>
          <div class="meta"><b>Deep 深底</b><p>应用图标底、深色界面</p><code>{DARK}</code></div>
        </div>
        <div class="swatch">
          <div class="color" style="background:#f0f1f4;border-bottom:1px solid var(--line)"></div>
          <div class="meta"><b>White 白</b><p>反白版本、镂空槽位</p><code>#FFFFFF</code></div>
        </div>
      </div>
    </section>

    <section class="card full">
      <h2>纯字标</h2>
      <div class="stage" style="min-height:100px">{wordmark}</div>
    </section>

  </div>

  <footer>
    <p>几何：256 网格，圆角方形面板 rx40，三条等距槽位，长-短-长节奏（中槽内收），小尺寸沿用同一套槽位。<br>
    字标已转曲为 SVG 矢量路径，自包含、不依赖外部字体，也无需在系统里安装字体。<br>
    本页由 <code>build_preview.py</code> 从最终 SVG 自动生成；修改标识后重新运行 <code>build_logo.py</code> 与 <code>build_preview.py</code> 即可刷新。</p>
  </footer>

</div>
</body>
</html>
"""

out = os.path.join(HERE, "preview.html")
with open(out, "w", encoding="utf-8") as fh:
    fh.write(page)
print("wrote", out)
