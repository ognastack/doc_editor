"""Count the words in every note of a vault, longest first."""

import pathlib
import sys


def words(path: pathlib.Path) -> int:
    text = path.read_text(encoding="utf-8")
    # Skip the front matter between the first two `---` lines.
    if text.startswith("---\n"):
        _, _, text = text[4:].partition("\n---\n")
    return len(text.split())


def main(vault: str) -> None:
    counts = {p: words(p) for p in pathlib.Path(vault).rglob("*.md")}
    for path, n in sorted(counts.items(), key=lambda kv: -kv[1]):
        print(f"{n:>6}  {path.relative_to(vault)}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else ".")
