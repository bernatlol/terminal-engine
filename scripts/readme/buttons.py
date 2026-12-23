"""The two picture buttons under the header, 704 x 146, shown 300 pixels wide. Each one says where
it goes."""

import common as c

W, H = 704, 146


def button(name: str, label: str, face: str, edge: str, text: str) -> None:
    words = (
        f'<div style="width:100%;height:100%;display:flex;align-items:center;'
        f"justify-content:center;color:{text};font:800 50px 'JetBrains Mono',monospace;"
        f'letter-spacing:-2px;white-space:nowrap">{label}</div>'
    )
    # The edge below the face is what makes it look like something to press.
    body = c.block(4, 4, W - 8, H - 8, edge, 12) + c.block(4, 4, W - 8, H - 22, face, 12, words)
    c.save(c.shoot(body, W, H), name)


def build() -> None:
    cursor = ('<span style="display:inline-block;width:28px;height:54px;margin-left:16px;'
              'background:#14152A"></span>')
    button("button-start.png", f"&gt; How to start{cursor}", c.YELLOW, "#A8820B", "#14152A")
    button("button-today.png", "What works today", c.COBALT, c.COBALT_DEEP, "#fff")


if __name__ == "__main__":
    build()
