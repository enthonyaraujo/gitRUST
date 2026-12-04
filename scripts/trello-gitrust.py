#!/usr/bin/env python3
"""Read open cards from selected lists on the gitRUST Trello board."""

import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, Request, build_opener


BOARD = "xlfMvQY4"
DEFAULT_LISTS = ("Em andamento", "A fazer", "Documentos Importantes")
CARD_FIELDS = ("name", "desc", "shortUrl", "due", "dueComplete")


class TrelloError(Exception):
    """An error message that is safe to display without HTTP request details."""


class NoRedirects(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def load_credentials(explicit_path: Path | None) -> tuple[str, str]:
    if explicit_path is None:
        config_root = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        paths = [
            config_root / project / "trello.json"
            for project in ("gitrust", "layout-studio")
        ]
    else:
        paths = [explicit_path.expanduser()]

    for path in paths:
        try:
            with path.open(encoding="utf-8") as file:
                mode = os.fstat(file.fileno()).st_mode
                if not stat.S_ISREG(mode) or (os.name == "posix" and mode & 0o077):
                    raise TrelloError(f"Use a private credentials file with mode 600 at {path}.")
                credentials = json.load(file)
            key, token = credentials["key"], credentials["token"]
            if not all(
                isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_-]+", value)
                for value in (key, token)
            ):
                raise ValueError
            return key, token
        except FileNotFoundError:
            continue
        except (OSError, ValueError, KeyError, TypeError):
            raise TrelloError(f"Could not load Trello credentials from {path}.") from None

    raise TrelloError("Trello credentials not found at " + " or ".join(map(str, paths)) + ".")


def read_cards(key: str, token: str, list_names: list[str]) -> list[dict]:
    opener = build_opener(NoRedirects())

    def read(path: str, **query: str) -> list[dict]:
        request = Request(
            f"https://api.trello.com/1/{path}?{urlencode(query)}",
            headers={"Authorization": f'OAuth oauth_consumer_key="{key}", oauth_token="{token}"'},
            method="GET",
        )
        with opener.open(request, timeout=15) as response:
            return json.load(response)

    board_lists = read(f"boards/{BOARD}/lists", filter="open", fields="name")
    selected = []
    for name in list_names:
        matches = [item["id"] for item in board_lists if item["name"] == name]
        if len(matches) != 1:
            raise TrelloError(
                f"Expected one open list named {name!r} on gitRUST. Found {len(matches)}."
            )
        list_id = matches[0]
        if not re.fullmatch(r"[0-9a-f]{24}", list_id):
            raise TrelloError("Trello returned an invalid list identifier.")
        cards = read(f"lists/{list_id}/cards", filter="open", fields=",".join(CARD_FIELDS))
        selected.append({
            "name": name,
            "cards": [{field: card[field] for field in CARD_FIELDS} for card in cards],
        })
    return selected


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--list", action="append", metavar="NAME",
        help="Select an open list by name. Repeat as needed.",
    )
    parser.add_argument(
        "--config", type=Path, metavar="PATH",
        help="Use this credentials file instead of the defaults.",
    )
    args = parser.parse_args()
    try:
        key, token = load_credentials(args.config)
        names = list(dict.fromkeys(args.list or DEFAULT_LISTS))
        result = {"board": "gitRUST", "lists": read_cards(key, token, names)}
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except TrelloError as error:
        print(error, file=sys.stderr)
        return 1
    except HTTPError as error:
        print(f"Trello returned HTTP {error.code}. Check the read token and board access.", file=sys.stderr)
        return 1
    except (OSError, ValueError, KeyError, TypeError):
        print("Could not read the gitRUST board. Check connectivity and the Trello response.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
