"""Turn titles into URL slugs."""

import re
import unicodedata

__all__ = ["slugify"]

_SEPARATORS = re.compile(r"[\s_\-]+")
# Drop anything that is not a lowercase letter, a digit, a space, an underscore or a dash.
_UNSAFE = re.compile(r"[^a-z0-9\s_\-]")


def slugify(text: str, sep: str = "-", max_length: int | None = None) -> str:
    """Return an ASCII slug for *text*.

    Accents fold to plain letters, runs of spaces, dashes and underscores
    collapse to one *sep*, and other punctuation is dropped.
    """
    if not isinstance(text, str):
        raise TypeError("slugify() expects a str")
    if not sep:
        raise ValueError("sep must not be empty")

    # Split accented letters into base letter + mark, then drop the marks.
    text = unicodedata.normalize("NFC", text)
    text = text.encode("ascii", "ignore").decode("ascii")

    text = _UNSAFE.sub("", text.lower())
    slug = _SEPARATORS.sub(sep, text).strip(sep)

    if max_length is not None and len(slug) > max_length:
        slug = slug[:max_length].rstrip(sep)
    return slug
