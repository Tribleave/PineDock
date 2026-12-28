"""在当前目录列出照片，仅打印名称和大小。"""
from pathlib import Path

for photo in sorted(Path.cwd().iterdir()):
    if photo.is_file() and photo.suffix.lower() in {".png", ".jpg", ".jpeg"}:
        print(f"{photo.name}  {photo.stat().st_size:,} bytes")
