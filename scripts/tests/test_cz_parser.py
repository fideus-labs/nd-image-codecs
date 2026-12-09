"""`.cz.toml`'s `commit_parser`, applied the way commitizen 4.17 applies it.

`commitizen.changelog.generate_tree_from_commits` matches the parser against
`title + "\\n\\n" + body` with `re.MULTILINE`, then against each blank-line
paragraph of the body with `re.MULTILINE | re.DOTALL`, always with `re.match`.
A `BREAKING CHANGE:` footer reaches 💥 Breaking Changes only through the second.
"""

from __future__ import annotations

import pathlib
import re
import tomllib

REPO = pathlib.Path(__file__).resolve().parents[2]
PARSER = tomllib.loads((REPO / ".cz.toml").read_text(encoding="utf-8"))["tool"][
    "commitizen"
]["customize"]["commit_parser"]
SUBJECT = re.compile(PARSER, re.MULTILINE)
PARAGRAPH = re.compile(PARSER, re.MULTILINE | re.DOTALL)


def test_footer_alone_is_breaking():
    m = PARAGRAPH.match("BREAKING CHANGE: use the new API")
    assert (m["change_type"], m["message"]) == ("BREAKING CHANGE", "use the new API")


def test_footer_after_other_footers_is_breaking():
    for block in ("Refs: #123\nBREAKING CHANGE: use the new API",
                  "Refs #123\nReviewed-by: Z\nBREAKING CHANGE: use the new API",
                  "Refs: #123\n see tracking issue\nBREAKING CHANGE: use the new API"):
        m = PARAGRAPH.match(block)
        assert (m["change_type"], m["message"]) == ("BREAKING CHANGE", "use the new API")


def test_a_leading_type_line_is_kept():
    # What the parser did before it skipped footers: the first line wins.
    m = PARAGRAPH.match("fix: retain alpha\nfeat: retain beta")
    assert (m["change_type"], m["message"]) == ("fix", "retain alpha\nfeat: retain beta")


def test_prose_paragraph_is_not_an_entry():
    assert PARAGRAPH.match("The loop recomputed `pos + 2 + len`.\nNote: twice.") is None
    # Footer lines are skipped only on the way to a breaking footer.
    assert PARAGRAPH.match("Note: see below.\nfix: internal workaround") is None


def test_breaking_description_runs_to_the_paragraph_end():
    # Deliberate, as in commitizen's own parser: commits.md says to end the
    # paragraph after the description rather than cut it at a footer-shaped line.
    m = PARAGRAPH.match("BREAKING CHANGE: use new API\nReviewed-by: Alice")
    assert m["message"] == "use new API\nReviewed-by: Alice"


def test_subject_still_parses_with_a_body():
    for message, want in (
        ("refactor(codestream)!: derive offsets\n\nRefs: #1\nBREAKING CHANGE: x",
         ("refactor", "codestream", "!", "derive offsets")),
        ("docs: add a page\n\nbody text", ("docs", None, None, "add a page")),
    ):
        m = SUBJECT.match(message)
        assert (m["change_type"], m["scope"], m["breaking"], m["message"]) == want
