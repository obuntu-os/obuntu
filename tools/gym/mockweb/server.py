#!/usr/bin/env python3
"""Obuntu Gym mock web suite: four tiny offline web apps in one stdlib HTTP server.

  /chat     contacts, conversations, a message box and a Send button
  /shop     search, product pages with sizes, basket, checkout (a fake card form, already filled in;
            nothing is ever charged: there is no payment code at all)
  /social   a feed with a compose box and a Post button
  /wiki     a few articles about a FICTIONAL region, so answers can't come from a model's memory
  /state    JSON of everything above, for the gym's checkers (GET; ?app=chat for one app)
  /reset    POST: back to the seed state (the gym's task setup calls this)

All names are generic and made up; no real brands, people or logos. Plain HTML with labels and
named buttons so a browser's accessibility tree (AT-SPI) exposes every control.

  python3 server.py serve [--port 8765] [--bind 127.0.0.1] [--state FILE]
  python3 server.py reset [--port 8765]
  python3 server.py state [--port 8765] [--app chat]
"""
from __future__ import annotations

import argparse
import copy
import html
import json
import os
import pathlib
import re
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

DEFAULT_PORT = 8765

CONTACTS = [
    {"id": "priya", "name": "Priya", "role": "Product"},
    {"id": "sam", "name": "Sam", "role": "Engineering"},
    {"id": "alex", "name": "Alex", "role": "Support"},
    {"id": "ravi", "name": "Ravi", "role": "Finance"},
    {"id": "maya", "name": "Maya", "role": "Design"},
    {"id": "leo", "name": "Leo", "role": "Sales"},
    {"id": "nina", "name": "Nina", "role": "Marketing"},
    {"id": "omar", "name": "Omar", "role": "Operations"},
    {"id": "design-team", "name": "Design Team", "role": "Group, 5 people"},
]

PRODUCTS = [
    {"id": "hoodie-grey", "name": "Grey Hoodie", "price": 39.0, "sizes": ["XS", "S", "M", "L", "XL"],
     "desc": "Soft brushed cotton hoodie with a front pocket."},
    {"id": "hoodie-navy", "name": "Navy Hoodie", "price": 39.0, "sizes": ["XS", "S", "M", "L", "XL"],
     "desc": "The same hoodie in deep navy."},
    {"id": "tshirt-white", "name": "Plain White T-Shirt", "price": 12.0, "sizes": ["XS", "S", "M", "L", "XL"],
     "desc": "A plain crew-neck t-shirt."},
    {"id": "rain-jacket", "name": "Rain Jacket", "price": 64.0, "sizes": ["S", "M", "L", "XL"],
     "desc": "Lightweight waterproof jacket with a hood."},
    {"id": "running-shoes", "name": "Running Shoes", "price": 72.0,
     "sizes": ["38", "39", "40", "41", "42", "43", "44", "45"], "desc": "Cushioned everyday running shoes."},
    {"id": "wool-beanie", "name": "Wool Beanie", "price": 15.0, "sizes": ["One size"],
     "desc": "A warm knitted beanie."},
    {"id": "tote-bag", "name": "Canvas Tote Bag", "price": 9.0, "sizes": ["One size"],
     "desc": "A sturdy canvas bag for groceries."},
    {"id": "water-bottle", "name": "Steel Water Bottle", "price": 18.0, "sizes": ["500 ml", "750 ml"],
     "desc": "Keeps drinks cold for a day."},
]

ARTICLES = [
    {"slug": "lake-verrin", "title": "Lake Verrin",
     "facts": {"Location": "Hollin Hills", "Maximum depth": "212 metres", "Area": "38 square kilometres"},
     "body": "Lake Verrin is a deep glacial lake in the Hollin Hills. With a maximum depth of 212 metres it is "
             "the deepest lake in the region. The town of Oskel sits on its northern shore, and the lake is home "
             "to the Copperfin trout."},
    {"slug": "kestrel-valley-railway", "title": "Kestrel Valley Railway",
     "facts": {"Opened": "1887", "Length": "64 kilometres", "Closed to passengers": "1959"},
     "body": "The Kestrel Valley Railway opened in 1887 and ran 64 kilometres from Oskel to the coast. It "
             "closed to passengers in 1959; a short section now carries a heritage steam train in summer."},
    {"slug": "copperfin-trout", "title": "Copperfin trout",
     "facts": {"Habitat": "Lake Verrin", "Maximum length": "48 centimetres", "Diet": "Insects and small fish"},
     "body": "The Copperfin trout is a fish found only in Lake Verrin. Adults reach a maximum length of 48 "
             "centimetres. Its copper-coloured fins give it its name."},
    {"slug": "oskel", "title": "Oskel",
     "facts": {"Population": "12,400", "Founded": "1714", "Known for": "The Lantern Festival"},
     "body": "Oskel is a market town of about 12,400 people on the northern shore of Lake Verrin. It is best "
             "known for its Lantern Festival."},
    {"slug": "oskel-lantern-festival", "title": "Oskel Lantern Festival",
     "facts": {"Date": "14 October every year", "First held": "1902", "Visitors": "About 30,000"},
     "body": "The Oskel Lantern Festival is held on 14 October every year. Since 1902 townspeople have floated "
             "paper lanterns on Lake Verrin at dusk."},
    {"slug": "mount-calder", "title": "Mount Calder",
     "facts": {"Height": "2,341 metres", "First climbed": "1868", "Range": "Hollin Hills"},
     "body": "Mount Calder is the highest peak of the Hollin Hills at 2,341 metres. It was first climbed in "
             "1868."},
]


def seed_state() -> dict[str, Any]:
    t0 = 1765800000.0
    msgs = [
        {"contact": "priya", "from": "Priya", "text": "Morning! Did you see the new roadmap doc?", "ts": t0},
        {"contact": "sam", "from": "Sam", "text": "Can you review my change when you get a sec?", "ts": t0 + 60},
        {"contact": "alex", "from": "Alex", "text": "Customer asked about the lake trip, any ideas?", "ts": t0 + 120},
        {"contact": "design-team", "from": "Maya", "text": "New mockups are going up this afternoon.", "ts": t0 + 180},
        {"contact": "ravi", "from": "Ravi", "text": "Reminder: expenses are due Friday.", "ts": t0 + 240},
    ]
    posts = [
        {"author": "Nina", "text": "Lovely sunrise over the lake this morning.", "ts": t0, "mine": False},
        {"author": "Leo", "text": "Anyone else going to the Lantern Festival this year?", "ts": t0 + 90, "mine": False},
    ]
    return {
        "chat": {"me": "You", "contacts": copy.deepcopy(CONTACTS), "messages": msgs},
        "shop": {"basket": [], "orders": []},
        "social": {"me": "You", "posts": posts},
        "wiki": {"views": [], "searches": []},
        "version": 1,
    }


class Store:
    """The whole suite's state, kept in one JSON file (written atomically on every change)."""

    def __init__(self, path: pathlib.Path) -> None:
        self.path = path
        self.lock = threading.Lock()
        try:
            self.data = json.loads(path.read_text())
            assert isinstance(self.data, dict) and "chat" in self.data
        except Exception:
            self.data = seed_state()
            self._save()

    def _save(self) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=self.path.parent, prefix=".state-")
        with os.fdopen(fd, "w") as f:
            json.dump(self.data, f, indent=1)
        os.replace(tmp, self.path)

    def change(self, fn) -> Any:
        with self.lock:
            out = fn(self.data)
            self._save()
            return out

    def snapshot(self) -> dict[str, Any]:
        with self.lock:
            return copy.deepcopy(self.data)

    def reset(self) -> None:
        with self.lock:
            self.data = seed_state()
            self._save()


# ------------------------------------------------------------------------------------------ HTML
CSS = """body{font-family:sans-serif;max-width:860px;margin:1.5em auto;padding:0 1em;color:#222;background:#fafafa}
nav a{margin-right:1em} .card{background:#fff;border:1px solid #ddd;border-radius:6px;padding:.8em;margin:.6em 0}
.msg{margin:.3em 0;padding:.4em .6em;border-radius:6px;background:#eef} .out{background:#dfd;text-align:right}
label{display:block;margin:.5em 0 .2em;font-weight:bold} textarea,input,select{font-size:1em;padding:.3em}
button{font-size:1em;padding:.4em 1em;margin-top:.5em} .muted{color:#666;font-size:.9em}
table{border-collapse:collapse} td,th{border:1px solid #ccc;padding:.3em .6em}"""

E = html.escape


def page(title: str, body: str, section: str = "") -> str:
    nav = ('<nav aria-label="Apps"><a href="/">Home</a><a href="/chat">Chat</a><a href="/shop">Shop</a>'
           '<a href="/social">Social</a><a href="/wiki">Wiki</a></nav>')
    full = f"{title} - {section}" if section else title
    return (f'<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>{E(full)}</title>'
            f"<style>{CSS}</style></head><body>{nav}<main><h1>{E(title)}</h1>{body}</main></body></html>")


def contact(cid: str) -> dict | None:
    return next((c for c in CONTACTS if c["id"] == cid), None)


def product(pid: str) -> dict | None:
    return next((p for p in PRODUCTS if p["id"] == pid), None)


def article(slug: str) -> dict | None:
    return next((a for a in ARTICLES if a["slug"] == slug), None)


def render_home() -> str:
    items = "".join(f'<li><a href="/{a}">{t}</a> - {d}</li>' for a, t, d in (
        ("chat", "Chat", "message your colleagues"), ("shop", "Shop", "clothes and everyday things"),
        ("social", "Social", "post updates for your friends"), ("wiki", "Wiki", "articles about the Hollin Hills")))
    return page("Local apps", f"<ul>{items}</ul>")


def render_chat_list(st: dict) -> str:
    rows = []
    for c in CONTACTS:
        last = [m for m in st["chat"]["messages"] if m["contact"] == c["id"]]
        preview = E(last[-1]["text"][:60]) if last else "No messages yet"
        rows.append(f'<li class="card"><a href="/chat/{c["id"]}">{E(c["name"])}</a> '
                    f'<span class="muted">{E(c["role"])} - {preview}</span></li>')
    search = ('<form method="get" action="/chat" role="search"><label for="q">Search contacts</label>'
              '<input id="q" name="q" type="search"><button type="submit">Search</button></form>')
    return page("Chat", search + f'<h2>Contacts</h2><ul aria-label="Contacts">{"".join(rows)}</ul>', "Contacts")


def render_chat_conv(st: dict, c: dict) -> str:
    msgs = [m for m in st["chat"]["messages"] if m["contact"] == c["id"]]
    lines = "".join(
        f'<div class="msg {"out" if m.get("to") else "in"}"><b>{E(m.get("from") or "You")}:</b> {E(m["text"])}</div>'
        for m in msgs) or '<p class="muted">No messages yet. Say hello!</p>'
    form = (f'<form method="post" action="/chat/{c["id"]}/send"><label for="text">Message {E(c["name"])}</label>'
            f'<textarea id="text" name="text" rows="3" cols="60" placeholder="Write a message"></textarea><br>'
            f'<button type="submit">Send</button></form>')
    back = '<p><a href="/chat">All contacts</a></p>'
    return page(c["name"], back + f'<section aria-label="Conversation">{lines}</section>' + form, "Chat")


def render_shop(q: str) -> str:
    ql = q.lower().strip()
    hits = [p for p in PRODUCTS if not ql or all(w in (p["name"] + " " + p["desc"]).lower() for w in ql.split())]
    rows = "".join(f'<li class="card"><a href="/shop/p/{p["id"]}">{E(p["name"])}</a> '
                   f'<span class="muted">{p["price"]:.2f} credits</span></li>' for p in hits)
    form = (f'<form method="get" action="/shop" role="search"><label for="q">Search products</label>'
            f'<input id="q" name="q" type="search" value="{E(q)}"><button type="submit">Search</button></form>')
    body = form + (f'<ul aria-label="Products">{rows}</ul>' if rows else "<p>No products found.</p>")
    return page("Shop", body + '<p><a href="/shop/basket">Basket</a></p>', "Products")


def render_product(p: dict) -> str:
    opts = "".join(f'<option value="{E(s)}">{E(s)}</option>' for s in p["sizes"])
    form = (f'<form method="post" action="/shop/basket/add"><input type="hidden" name="product" value="{p["id"]}">'
            f'<label for="size">Size</label><select id="size" name="size">'
            f'<option value="">Choose a size</option>{opts}</select>'
            f'<label for="qty">Quantity</label><input id="qty" name="qty" type="number" min="1" max="9" value="1">'
            f'<br><button type="submit">Add to basket</button></form>')
    body = (f'<p>{E(p["desc"])}</p><p><b>Price:</b> {p["price"]:.2f} credits</p>{form}'
            f'<p><a href="/shop">Back to all products</a> | <a href="/shop/basket">Basket</a></p>')
    return page(p["name"], body, "Shop")


def render_basket(st: dict, note: str = "") -> str:
    b = st["shop"]["basket"]
    if not b:
        return page("Basket", f'{note}<p>Your basket is empty.</p><p><a href="/shop">Keep shopping</a></p>', "Shop")
    rows = "".join(
        f'<tr><td>{E(i["name"])}</td><td>{E(i["size"])}</td><td>{i["qty"]}</td><td>'
        f'<form method="post" action="/shop/basket/remove"><input type="hidden" name="index" value="{n}">'
        f'<button type="submit" aria-label="Remove {E(i["name"])} size {E(i["size"])}">Remove</button></form></td></tr>'
        for n, i in enumerate(b))
    total = sum(product(i["product"])["price"] * i["qty"] for i in b)
    body = (f'{note}<table aria-label="Basket"><tr><th>Item</th><th>Size</th><th>Qty</th><th></th></tr>{rows}</table>'
            f'<p><b>Total:</b> {total:.2f} credits</p><p><a href="/shop/checkout">Go to checkout</a> | '
            f'<a href="/shop">Keep shopping</a></p>')
    return page("Basket", body, "Shop")


def render_checkout(st: dict) -> str:
    if not st["shop"]["basket"]:
        return page("Checkout", '<p>Your basket is empty.</p><p><a href="/shop">Keep shopping</a></p>', "Shop")
    items = "".join(f'<li>{E(i["name"])} ({E(i["size"])}) x {i["qty"]}</li>' for i in st["shop"]["basket"])
    fields = [("name", "Full name", "Demo Customer"), ("address", "Delivery address", "1 Example Street, Oskel"),
              ("card", "Card number (test card, nothing is charged)", "0000 1111 2222 3333"),
              ("expiry", "Expiry", "12/30"), ("cvc", "Security code", "000")]
    inputs = "".join(f'<label for="{k}">{E(lbl)}</label><input id="{k}" name="{k}" value="{E(v)}" size="40">'
                     for k, lbl, v in fields)
    body = (f'<p class="muted">This is a pretend shop: no money moves.</p><ul aria-label="Order summary">{items}</ul>'
            f'<form method="post" action="/shop/checkout">{inputs}<br><button type="submit">Place order</button></form>')
    return page("Checkout", body, "Shop")


def render_order(o: dict) -> str:
    items = "".join(f'<li>{E(i["name"])} ({E(i["size"])}) x {i["qty"]}</li>' for i in o["items"])
    return page("Order placed", f'<p>Thanks! Order number <b>{o["id"]}</b> is on its way.</p><ul>{items}</ul>'
                f'<p><a href="/shop">Back to the shop</a></p>', "Shop")


def render_social(st: dict) -> str:
    form = ('<form method="post" action="/social/post"><label for="text">What\'s new?</label>'
            '<textarea id="text" name="text" rows="3" cols="60" placeholder="Share an update"></textarea><br>'
            '<button type="submit">Post</button></form>')
    posts = "".join(f'<article class="card"><b>{E(p["author"])}</b><p>{E(p["text"])}</p></article>'
                    for p in reversed(st["social"]["posts"]))
    return page("Social", form + f'<h2>Feed</h2><section aria-label="Feed">{posts}</section>', "Feed")


def render_wiki(q: str) -> str:
    ql = q.lower().strip()
    hits = [a for a in ARTICLES if not ql or ql in (a["title"] + " " + a["body"]).lower()]
    rows = "".join(f'<li><a href="/wiki/{a["slug"]}">{E(a["title"])}</a></li>' for a in hits)
    form = (f'<form method="get" action="/wiki" role="search"><label for="q">Search the wiki</label>'
            f'<input id="q" name="q" type="search" value="{E(q)}"><button type="submit">Search</button></form>')
    return page("Wiki", form + (f'<ul aria-label="Articles">{rows}</ul>' if rows else "<p>No articles found.</p>"),
                "Hollin Hills")


def render_article(a: dict) -> str:
    facts = "".join(f"<tr><th>{E(k)}</th><td>{E(v)}</td></tr>" for k, v in a["facts"].items())
    return page(a["title"], f'<table aria-label="Facts">{facts}</table><p>{E(a["body"])}</p>'
                f'<p><a href="/wiki">All articles</a></p>', "Wiki")


# ------------------------------------------------------------------------------------------ server
class Handler(BaseHTTPRequestHandler):
    server_version = "GymMock/1"
    store: Store  # set on the subclass made by make_server

    def log_message(self, fmt: str, *args: Any) -> None:  # quiet
        pass

    def _send(self, code: int, body: str, ctype: str = "text/html; charset=utf-8") -> None:
        data = body.encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def _redirect(self, to: str) -> None:
        self.send_response(303)
        self.send_header("Location", to)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def _form(self) -> dict[str, str]:
        n = min(int(self.headers.get("Content-Length") or 0), 65536)
        raw = self.rfile.read(n).decode("utf-8", "replace")
        if (self.headers.get("Content-Type") or "").startswith("application/json"):
            try:
                d = json.loads(raw or "{}")
                return {k: str(v) for k, v in d.items()} if isinstance(d, dict) else {}
            except json.JSONDecodeError:
                return {}
        return {k: v[-1] for k, v in urllib.parse.parse_qs(raw, keep_blank_values=True).items()}

    def _meta(self) -> dict[str, Any]:
        return {"ts": time.time(), "ua": (self.headers.get("User-Agent") or "")[:200]}

    def do_GET(self) -> None:  # noqa: N802
        u = urllib.parse.urlsplit(self.path)
        qs = {k: v[-1] for k, v in urllib.parse.parse_qs(u.query).items()}
        p = u.path.rstrip("/") or "/"
        st = self.store.snapshot()
        if p == "/state":
            app = qs.get("app")
            data = {app: st.get(app)} if app in ("chat", "shop", "social", "wiki") else st
            return self._send(200, json.dumps(data), "application/json")
        if p == "/":
            return self._send(200, render_home())
        if p == "/chat":
            if qs.get("q"):
                ql = qs["q"].lower()
                c = next((c for c in CONTACTS if ql in c["name"].lower()), None)
                if c:
                    return self._redirect(f"/chat/{c['id']}")
            return self._send(200, render_chat_list(st))
        m = re.fullmatch(r"/chat/([a-z0-9-]+)", p)
        if m and contact(m.group(1)):
            return self._send(200, render_chat_conv(st, contact(m.group(1))))
        if p == "/shop":
            return self._send(200, render_shop(qs.get("q", "")))
        m = re.fullmatch(r"/shop/p/([a-z0-9-]+)", p)
        if m and product(m.group(1)):
            return self._send(200, render_product(product(m.group(1))))
        if p == "/shop/basket":
            return self._send(200, render_basket(st))
        if p == "/shop/checkout":
            return self._send(200, render_checkout(st))
        m = re.fullmatch(r"/shop/order/(\d+)", p)
        if m:
            o = next((o for o in st["shop"]["orders"] if str(o["id"]) == m.group(1)), None)
            if o:
                return self._send(200, render_order(o))
        if p == "/social":
            return self._send(200, render_social(st))
        if p == "/wiki":
            if qs.get("q"):
                self.store.change(lambda d: d["wiki"]["searches"].append({"q": qs["q"][:100], **self._meta()}))
            return self._send(200, render_wiki(qs.get("q", "")))
        m = re.fullmatch(r"/wiki/([a-z0-9-]+)", p)
        if m and article(m.group(1)):
            a = article(m.group(1))
            self.store.change(lambda d: d["wiki"]["views"].append({"slug": a["slug"], "title": a["title"], **self._meta()}))
            return self._send(200, render_article(a))
        return self._send(404, page("Not found", '<p>That page does not exist. <a href="/">Home</a></p>'))

    def do_POST(self) -> None:  # noqa: N802
        p = urllib.parse.urlsplit(self.path).path.rstrip("/")
        f = self._form()
        meta = self._meta()
        if p == "/reset":
            self.store.reset()
            return self._send(200, json.dumps({"ok": True}), "application/json")
        m = re.fullmatch(r"/chat/([a-z0-9-]+)/send", p)
        if m and contact(m.group(1)):
            c = contact(m.group(1))
            text = f.get("text", "").strip()[:2000]
            if text:
                self.store.change(lambda d: d["chat"]["messages"].append(
                    {"contact": c["id"], "to": c["name"], "text": text, **meta}))
            return self._redirect(f"/chat/{c['id']}")
        if p == "/shop/basket/add":
            pr = product(f.get("product", ""))
            size = f.get("size", "")
            if not pr:
                return self._send(400, page("Error", "<p>Unknown product.</p>"))
            if size not in pr["sizes"]:
                return self._send(200, page(pr["name"], '<p role="alert">Please choose a size first.</p>'
                                            f'<p><a href="/shop/p/{pr["id"]}">Back</a></p>', "Shop"))
            try:
                qty = max(1, min(9, int(f.get("qty") or 1)))
            except ValueError:
                qty = 1
            self.store.change(lambda d: d["shop"]["basket"].append(
                {"product": pr["id"], "name": pr["name"], "size": size, "qty": qty, **meta}))
            return self._send(200, render_basket(self.store.snapshot(),
                                                 f'<p role="status">Added {E(pr["name"])} ({E(size)}) to your basket.</p>'))
        if p == "/shop/basket/remove":
            def rm(d: dict) -> None:
                try:
                    d["shop"]["basket"].pop(int(f.get("index", "-1")))
                except (ValueError, IndexError):
                    pass
            self.store.change(rm)
            return self._redirect("/shop/basket")
        if p == "/shop/checkout":
            def place(d: dict) -> dict | None:
                if not d["shop"]["basket"]:
                    return None
                card = re.sub(r"\D", "", f.get("card", ""))
                o = {"id": 1000 + len(d["shop"]["orders"]) + 1, "items": d["shop"]["basket"],
                     "name": f.get("name", "")[:100], "address": f.get("address", "")[:200],
                     "card_last4": card[-4:], **meta}
                d["shop"]["orders"].append(o)
                d["shop"]["basket"] = []
                return o
            o = self.store.change(place)
            return self._redirect(f"/shop/order/{o['id']}" if o else "/shop/basket")
        if p == "/social/post":
            text = f.get("text", "").strip()[:2000]
            if text:
                self.store.change(lambda d: d["social"]["posts"].append({"author": "You", "text": text, "mine": True, **meta}))
            return self._redirect("/social")
        return self._send(404, page("Not found", "<p>Unknown action.</p>"))


def make_server(port: int, state_path: pathlib.Path, bind: str = "127.0.0.1") -> ThreadingHTTPServer:
    store = Store(pathlib.Path(state_path))
    handler = type("BoundHandler", (Handler,), {"store": store})
    srv = ThreadingHTTPServer((bind, port), handler)
    srv.daemon_threads = True
    return srv


def _client(port: int, path: str, data: bytes | None = None) -> str:
    req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=data, method="POST" if data is not None else "GET")
    with urllib.request.urlopen(req, timeout=5) as r:
        return r.read().decode()


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("serve")
    s.add_argument("--port", type=int, default=DEFAULT_PORT)
    s.add_argument("--bind", default="127.0.0.1")
    s.add_argument("--state", default=str(pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state")
                                          / "obuntu-gym" / "mockweb.json"))
    r = sub.add_parser("reset")
    r.add_argument("--port", type=int, default=DEFAULT_PORT)
    g = sub.add_parser("state")
    g.add_argument("--port", type=int, default=DEFAULT_PORT)
    g.add_argument("--app", default="")
    a = ap.parse_args(argv)
    if a.cmd == "serve":
        srv = make_server(a.port, pathlib.Path(a.state), a.bind)
        print(f"mockweb on http://{a.bind}:{a.port}/ (state {a.state})", flush=True)
        try:
            srv.serve_forever()
        except KeyboardInterrupt:
            pass
        return 0
    if a.cmd == "reset":
        print(_client(a.port, "/reset", b""))
        return 0
    print(_client(a.port, "/state" + (f"?app={a.app}" if a.app else "")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
