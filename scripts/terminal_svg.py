"""Draw a terminal capture as an SVG terminal window, for the README and the docs.

The capture is what a program printed to a terminal, colours and all, as `script` records it:

    COLUMNS=88 script -q slim.ansi gglint slim claude
    python3 scripts/terminal_svg.py slim.ansi docs/public/slim.svg --command "uvx gglint slim claude"

It understands what gglint prints: carriage returns, erasing a line, backspaces, and the SGR
codes for bold, dim and 24-bit colour. Full and light shade blocks (`█`, `░`) are drawn as
rectangles, so a bar has no gaps between rows or letters whatever the font.
"""

import argparse
import html
import re

CELL_W = 8.4
LINE_H = 20.0
PAD_X = 20.0
TOP = 66.9  # The baseline of the first line, below the title bar.
FG = "#e6edf3"
DIM = "#7d8590"
BG = "#0d1117"
FONT = "ui-monospace,SFMono-Regular,'SF Mono',Menlo,Consolas,'Liberation Mono',monospace"
SEQUENCE = re.compile(r"\x1b\[([0-9;]*)([A-Za-z])")


def screen(text):
    """The lines the terminal ended up showing, each a list of (character, style)."""
    lines, line, col = [], [], 0
    style = {"color": None, "bold": False, "dim": False}
    at = 0
    while at < len(text):
        found = SEQUENCE.match(text, at)
        if found:
            params, command = found.groups()
            if command == "m":
                codes = [int(c) for c in params.split(";") if c] or [0]
                i = 0
                while i < len(codes):
                    code = codes[i]
                    if code == 0:
                        style = {"color": None, "bold": False, "dim": False}
                    elif code == 1:
                        style = {**style, "bold": True}
                    elif code == 2:
                        style = {**style, "dim": True}
                    elif code == 38 and codes[i + 1 : i + 2] == [2]:
                        r, g, b = codes[i + 2 : i + 5]
                        style = {**style, "color": f"#{r:02x}{g:02x}{b:02x}"}
                        i += 4
                    i += 1
            elif command == "K" and params == "2":
                line = []
            at = found.end()
            continue
        char = text[at]
        at += 1
        if char == "\n":
            lines.append(line)
            line, col = [], 0
        elif char == "\r":
            col = 0
        elif char == "\b":
            col = max(0, col - 1)
        elif char >= " ":
            while len(line) < col:
                line.append((" ", style))
            if col < len(line):
                line[col] = (char, style)
            else:
                line.append((char, style))
            col += 1
    lines.append(line)
    return lines


def runs(line):
    """Consecutive characters with the same style and kind, as (start column, text, style)."""
    out = []
    for col, (char, style) in enumerate(line):
        if out and out[-1][2] == style and (out[-1][1][-1] in "█░") == (char in "█░"):
            out[-1][1] += char
        else:
            out.append([col, char, style])
    return out


def draw(lines, command, title):
    width = PAD_X * 2 + CELL_W * max([len(line) for line in lines] + [len(command) + 2])
    height = TOP + LINE_H * (len(lines) + 1)
    plain = "\n".join("".join(c for c, _ in line).rstrip() for line in lines)
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width:.0f}" height="{height:.0f}" '
        f'viewBox="0 0 {width:.0f} {height:.0f}" role="img" aria-labelledby="title desc">',
        f'<title id="title">{html.escape(command)}</title>',
        f'<desc id="desc">{html.escape(plain)}</desc>',
        f"<style>text{{font-family:{FONT};font-size:14px;white-space:pre}}</style>",
        f'<rect width="{width:.0f}" height="{height:.0f}" rx="10" fill="{BG}" stroke="#30363d"/>',
        '<circle cx="20" cy="16" r="6" fill="#ff5f57"/>',
        '<circle cx="40" cy="16" r="6" fill="#febc2e"/>',
        '<circle cx="60" cy="16" r="6" fill="#28c840"/>',
        f'<text x="{width / 2:.1f}" y="21" fill="{DIM}" text-anchor="middle" '
        f'style="font-size:12px">{html.escape(title)}</text>',
        f'<text x="{PAD_X}" y="{TOP}" fill="{DIM}">$ <tspan fill="{FG}">{html.escape(command)}</tspan></text>',
    ]
    for row, line in enumerate(lines):
        baseline = TOP + LINE_H * (row + 1)
        for col, text, style in runs(line):
            x = PAD_X + CELL_W * col
            color = style["color"] or (DIM if style["dim"] else FG)
            if text[0] in "█░":
                opacity = ' fill-opacity=".45"' if text[0] == "░" else ""
                out.append(
                    f'<rect x="{x:.1f}" y="{baseline - 13:.1f}" width="{CELL_W * len(text):.1f}" '
                    f'height="16" fill="{color}"{opacity}/>'
                )
            elif text.strip():
                weight = ' font-weight="700"' if style["bold"] else ""
                xs = " ".join(f"{x + CELL_W * i:.1f}" for i in range(len(text)))
                out.append(f'<text x="{xs}" y="{baseline:.1f}" fill="{color}"{weight}>{html.escape(text)}</text>')
    out.append("</svg>")
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("capture", help="the terminal capture, as `script` writes it")
    parser.add_argument("output", help="the SVG file to write")
    parser.add_argument("--command", required=True, help="the command shown after the prompt")
    parser.add_argument("--title", default="zsh", help="the window's title")
    parser.add_argument("--start", help="begin at the first line containing this text")
    args = parser.parse_args()

    with open(args.capture, encoding="utf-8", errors="replace") as file:
        lines = screen(file.read())
    if args.start:
        first = next(i for i, line in enumerate(lines) if args.start in "".join(c for c, _ in line))
        lines = lines[first:]
    while lines and not "".join(c for c, _ in lines[-1]).strip():
        lines.pop()
    while lines and not "".join(c for c, _ in lines[0]).strip():
        lines.pop(0)
    with open(args.output, "w", encoding="utf-8") as file:
        file.write(draw(lines, args.command, args.title))


if __name__ == "__main__":
    main()
