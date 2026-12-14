from tinyslug.cli import main


def test_cli_prints_slug(capsys):
    assert main(["Hello", "World"]) == 0
    assert capsys.readouterr().out == "hello-world\n"


def test_cli_usage(capsys):
    assert main([]) == 2
    assert "usage" in capsys.readouterr().err
