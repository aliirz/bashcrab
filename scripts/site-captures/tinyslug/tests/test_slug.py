import pytest

from tinyslug import slugify

CASES = [
    ("Hello World", "hello-world"),
    ("hello world", "hello-world"),
    ("HELLO WORLD", "hello-world"),
    ("  padded  ", "padded"),
    ("multiple   spaces", "multiple-spaces"),
    ("tabs\there", "tabs-here"),
    ("new\nline", "new-line"),
    ("under_score", "under-score"),
    ("dash-already", "dash-already"),
    ("double--dash", "double-dash"),
    ("trailing-", "trailing"),
    ("-leading", "leading"),
    ("mixed _- seps", "mixed-seps"),
    ("Rust 1.89", "rust-189"),
    ("v0.3.1 release", "v031-release"),
    ("100% done", "100-done"),
    ("C++ tips", "c-tips"),
    ("C# basics", "c-basics"),
    ("Q&A", "qa"),
    ("What's new?", "whats-new"),
    ("Don't panic!", "dont-panic"),
    ("one, two, three", "one-two-three"),
    ("semi;colon", "semicolon"),
    ("colon: here", "colon-here"),
    ("slash/path", "slashpath"),
    ("back\\slash", "backslash"),
    ("(parens)", "parens"),
    ("[brackets]", "brackets"),
    ("{braces}", "braces"),
    ("<angle>", "angle"),
    ('quote "marks"', "quote-marks"),
    ("it's 'single'", "its-single"),
    ("a.b.c", "abc"),
    ("email@example.com", "emailexamplecom"),
    ("#hashtag", "hashtag"),
    ("$100 bill", "100-bill"),
    ("^caret^", "caret"),
    ("*stars*", "stars"),
    ("~tilde~", "tilde"),
    ("`tick`", "tick"),
    ("pipe | here", "pipe-here"),
    ("plus+minus", "plusminus"),
    ("equals = sign", "equals-sign"),
    ("a  -  b", "a-b"),
    ("123", "123"),
    ("007 agent", "007-agent"),
    ("2024-01-15", "2024-01-15"),
    ("x", "x"),
    ("X", "x"),
    ("ab", "ab"),
    ("CamelCase", "camelcase"),
    ("snake_case_name", "snake-case-name"),
    ("kebab-case-name", "kebab-case-name"),
    ("Title: Subtitle", "title-subtitle"),
    ("The End.", "the-end"),
    ("...dots...", "dots"),
    ("!!!", ""),
    ("   ", ""),
    ("", ""),
    ("-_-", ""),
    ("emoji \U0001F680 launch", "emoji-launch"),
    ("\u65e5\u672c\u8a9e text", "text"),
    ("Caf\u00e9  au lait", "cafe-au-lait"),
    ("MiXeD CaSe", "mixed-case"),
    ("Section 3.2", "section-32"),
    ("foo bar baz qux", "foo-bar-baz-qux"),
    ("a1 b2 c3", "a1-b2-c3"),
    ("end with space ", "end-with-space"),
    (" start with space", "start-with-space"),
    ("UPPER_lower", "upper-lower"),
    ("dots.and-dashes", "dotsand-dashes"),
    ("comma,separated", "commaseparated"),
    ("question?mark", "questionmark"),
    ("exclaim!mark", "exclaimmark"),
    ("at@sign", "atsign"),
    ("percent%sign", "percentsign"),
    ("ampersand & co", "ampersand-co"),
    ("hyphen - spaced", "hyphen-spaced"),
    ("__dunder__", "dunder"),
    ("--flags", "flags"),
]


@pytest.mark.parametrize("text, expected", CASES)
def test_slugify(text, expected):
    assert slugify(text) == expected


@pytest.mark.parametrize("sep", ["_", ".", "--"])
def test_custom_separator(sep):
    assert slugify("Hello big world", sep=sep) == sep.join(["hello", "big", "world"])


@pytest.mark.parametrize(
    "limit, expected", [(5, "hello"), (6, "hello"), (11, "hello-world"), (50, "hello-world")]
)
def test_max_length(limit, expected):
    assert slugify("Hello World", max_length=limit) == expected


def test_rejects_non_str():
    with pytest.raises(TypeError):
        slugify(42)


def test_rejects_empty_sep():
    with pytest.raises(ValueError):
        slugify("x", sep="")
