#!/usr/bin/env python3
"""Read and update cards on the gitRUST Trello board."""

import argparse
import json
import os
from pathlib import Path
import re
import stat
import subprocess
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


def request_client(key: str, token: str):
    opener = build_opener(NoRedirects())

    def request(path: str, changes: dict | None = None, **query: str):
        url = f"https://api.trello.com/1/{path}"
        if query:
            url += "?" + urlencode(query)
        headers = {"Authorization": f'OAuth oauth_consumer_key="{key}", oauth_token="{token}"'}
        data = None
        if changes is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(changes).encode("utf-8")
        request = Request(url, data=data, headers=headers, method="PUT" if data else "GET")
        with opener.open(request, timeout=15) as response:
            return json.load(response)

    return request


def load_write_token() -> str:
    try:
        result = subprocess.run(
            ["secret-tool", "lookup", "service", "gitrust-trello", "access", "write"],
            capture_output=True, text=True, timeout=15, check=True,
        )
    except (OSError, subprocess.SubprocessError):
        raise TrelloError("Could not read the gitRUST write token from the system keyring.") from None
    token = result.stdout.strip()
    if not re.fullmatch(r"[A-Za-z0-9_-]+", token):
        raise TrelloError("The gitRUST write token in the system keyring is invalid.")
    return token


def update_card(request, card_link: str, destination: str, report: str) -> dict:
    lists = request(f"boards/{BOARD}/lists", filter="open", fields="name")
    target = [item["id"] for item in lists if item["name"] == destination]
    if len(target) != 1:
        raise TrelloError(f"Expected one open gitRUST list named {destination!r}.")
    path = f"cards/{card_link}"
    card = request(path, fields="desc,idList,closed,shortUrl")
    if card["closed"] or card["idList"] not in {item["id"] for item in lists}:
        raise TrelloError("The card must be open and belong to the gitRUST board.")
    description = card["desc"]
    if report not in description:
        description += ("\n\n" if description else "") + report
    changes = {}
    if description != card["desc"]:
        changes["desc"] = description
    if target[0] != card["idList"]:
        changes["idList"] = target[0]
    if changes:
        request(path, changes)
        card = request(path, fields="desc,idList,closed,shortUrl")
    if card["closed"] or card["idList"] != target[0] or card["desc"] != description:
        raise TrelloError("Trello did not confirm the requested description and list.")
    return {"card": card["shortUrl"], "list": destination, "updated": bool(changes)}


def read_cards(read, list_names: list[str]) -> list[dict]:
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
    parser.add_argument("--update", metavar="CARD", help="Update a card by its short link ID.")
    parser.add_argument("--move-to", choices=("Em andamento", "REVISÃO (BACK END)", "REVISÃO (FRONT END)"))
    parser.add_argument("--append-report", type=Path, metavar="PATH", help="Append a UTF-8 report to the card.")
    args = parser.parse_args()
    if args.update:
        if not re.fullmatch(r"[A-Za-z0-9]{8}", args.update):
            parser.error("--update requires the eight-character card short link ID")
        if not args.move_to or not args.append_report or args.list:
            parser.error("--update requires --move-to and --append-report, without --list")
    elif args.move_to or args.append_report:
        parser.error("--move-to and --append-report require --update")
    try:
        key, token = load_credentials(args.config)
        if args.update:
            report = args.append_report.read_text(encoding="utf-8").strip()
            if not report:
                raise TrelloError("The report must contain text.")
            result = update_card(request_client(key, load_write_token()), args.update, args.move_to, report)
        else:
            names = list(dict.fromkeys(args.list or DEFAULT_LISTS))
            result = {"board": "gitRUST", "lists": read_cards(request_client(key, token), names)}
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except TrelloError as error:
        print(error, file=sys.stderr)
        return 1
    except HTTPError as error:
        print(f"Trello returned HTTP {error.code}. Check the token scopes and board access.", file=sys.stderr)
        return 1
    except (OSError, ValueError, KeyError, TypeError):
        print("Could not complete the gitRUST Trello request. Check connectivity and the Trello response.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
