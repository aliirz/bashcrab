"""Command line entry point: tinyslug "Some Title"."""

import sys

from .slug import slugify


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if not args:
        print("usage: tinyslug TEXT...", file=sys.stderr)
        return 2
    print(slugify(" ".join(args)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
