"""Opt-in seed data for an isolated library. Never read ExampleNotes."""
from hashlib import sha256
from pathlib import Path


SAMPLE = Path(__file__).resolve().parents[1] / "samples" / "examples"


def examples():
    image = (SAMPLE.parent / "precision.png").read_bytes()
    filename = sha256(image).hexdigest() + ".png"
    original = (SAMPLE / "有效精度.md").read_text(encoding="utf-8")
    intro = next(line for line in original.splitlines() if line.startswith("binary32"))
    conclusion = next(line for line in original.splitlines() if line.startswith("换到"))
    example = (SAMPLE / "算例" / "中点.md").read_text(encoding="utf-8").split("\n\n")[-1].strip()
    body = rf"""# 浮点数的有效精度

为什么在单精度浮点数中，给 **16777216** 加上 1，得到的结果还是它自己？

## 相邻浮点数的间距

{intro}

![中点两侧的可表示值](assets/{filename})

{conclusion} 对于规格化的二进制浮点数，记有效位数为 $p$，指数为 $e$，则相邻两个数的间距为

$$
\Delta = 2^{{e-(p-1)}} = 2^{{24-23}} = 2.
$$

## 中点落在哪一侧？

{example}

| 十进制整数 | 能否精确表示 | 保存后的值 |
| ---: | :---: | ---: |
| 16777216 | 能 | 16777216 |
| 16777217 | 不能 | 16777216 |
| 16777218 | 能 | 16777218 |

> 判断是否舍入到偶数，看的是保留下来的二进制有效数的最低位，不是十进制的个位。

## 用 Python 验证

通过 `struct` 的单精度格式进行一次写入和读回。

```python
import struct

for x in range(16777216, 16777219):
    y, = struct.unpack("f", struct.pack("f", x))
    print(x, int(y))
```
"""
    block = body[body.index("## 相邻"):].replace("## ", "### ")
    long = "# 长文试写\n\n" + "".join(
        f"## 第 {i} 组\n\n{block}\n<!-- 未知标记 {i}：原样保留 -->\n\n"
        for i in range(1, 301)
    ) + "# 附录\n\n长文结束。\n"
    tools = (SAMPLE / "Linux 工具.md").read_text(encoding="utf-8")
    section = tools[tools.index("## ss 与监听端口"):].split("<!--", 1)[0].strip()
    lookup = f"# Linux 工具\n\n从要解决的问题出发找命令。\n\n{section}\n"
    return {
        "precision": ("浮点数的有效精度", body),
        "scratch": ("自由书写", ""),
        "linux": ("Linux 工具", lookup),
        "long": ("长文试写", long),
    }, {filename: image}
