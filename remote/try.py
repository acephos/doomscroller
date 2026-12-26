#!/usr/bin/env python3
"""Tries doom-remote from outside, with a pretend window, pretend phones and a home of its own; the real ones are not touched.

    ./try.py SERVER [WORD]          everything whose name has WORD in it
    ./try.py --beside OLD SERVER    the same made-up days for two servers: every byte a phone gets has to be equal
"""
import json, os, random, re, select, shlex, signal, socket, subprocess, sys, tempfile, threading, time, traceback

HERE = os.path.dirname(os.path.realpath(__file__))


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


def until(what, seconds=3.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        got = what()
        if got: return got
        time.sleep(0.003)
    raise AssertionError("waited in vain")


class Window:
    """Stands in for the doomscroller: one command, one state; after `follow`, every new state."""
    def __init__(self, path, state=None, frozen=False):
        self.path, self.state, self.did, self.links, self.frozen = path, state or status(1), [], [], frozen
        try: os.unlink(path)
        except FileNotFoundError: pass
        self.s = socket.socket(socket.AF_UNIX); self.s.bind(path); self.s.listen(50); self.over = False
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            try: c, _ = self.s.accept()
            except OSError: return
            if self.over: c.close(); return
            if self.frozen: self.links.append(c); continue
            threading.Thread(target=self.attend, args=(c,), daemon=True).start()

    def attend(self, c):
        f = c.makefile("rb"); first = f.readline().decode().strip()
        if first != "follow":
            self.did.append(first)
            try: c.sendall((self.state + "\n").encode())
            except OSError: pass
            c.close(); return
        try:
            self.links.append(c); c.sendall((self.state + "\n").encode())
            for l in f: self.did.append(l.decode().strip())
        except OSError: pass
        self.did.append("(gone)")
        if c in self.links: self.links.remove(c)

    def say(self, state):
        self.state = state
        for c in list(self.links):
            try: c.sendall((state + "\n").encode())
            except OSError: pass

    def close(self):
        self.over = True
        try:
            k = socket.socket(socket.AF_UNIX); k.connect(self.path); k.close()
        except OSError: pass
        self.s.close()
        for c in list(self.links):
            try: c.shutdown(2)
            except OSError: pass


def post(r, k):
    words = ["", "hi", 'say "no" \\ back', "two\nlines\tand a tab", "ünïcödé 🎞 ] } { [ ,", "x" * 700, "\u0001\u001f"]
    p = {"id": f"p{k}", "author": r.choice(words), "handle": r.choice(["bob", "", "a.b_c"]), "text": r.choice(words), "likes": r.choice([0, 7, 123456]),
         "replies": r.choice([0, 3]), "media": r.choice([0, 1, 4]), "chat": r.choice(["", "", "e/t"])}
    for f in ("liked", "reposted", "following", "interested", "disliked", "shared"): p[f] = r.random() < .2
    if r.random() < .1: p["extra"] = {"deep": [1, {"id": "no", "liked": True}]}
    return p


def status(heard, r=random.Random(1), phone="ph"):
    b = lambda p=.5: r.random() < p
    v = {"open": b(.9), "source": r.choice(["x", "ig"]), "auto": b(), "muted": b(), "volume": r.choice([None, 0, 40, 90]), "refreshing": b(.1), "paused": b(),
         "speed": r.randrange(8), "signed_out": b(.1), "video": b(), "top": b(), "time": r.choice([0, 0.0, 3.99, 1.5e-7, 12.0, 77.25]), "length": r.choice([0, 30, 30.5]),
         "thread": b(.2), "can_dive": b(.2), "viewing": r.randrange(3), "depth": r.randrange(3), "note": r.choice(["", "Sent", 'a "quote"']), "heard": heard,
         "wants": r.choice(["", "ig bob"]), "ordered": r.choice([["", False, ""], ["a-1", True, "e/t"], ["a-2", False, "It \"failed\""]]),
         "accounts": [{"source": s, "dir": d, "name": "@é" + d, "on": b()} for s in ("x", "ig") for d in ("browser", "two")][:r.randrange(5)],
         "marks": {phone: r.randrange(5), "other": 99}}
    if b(.9): v["post"] = post(r, r.randrange(40))
    elif b(): v["post"] = None
    near = {"before": [post(r, r.randrange(40)) for _ in range(r.randrange(3))], "after": [post(r, r.randrange(40)) for _ in range(r.randrange(4))]}
    if b(): near["other"] = r.choice([None, post(r, r.randrange(40))])
    v["near"] = near
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


class Server:
    """A server with a home of its own."""
    def __init__(self, program, window=True, env={}, t3=None):
        self.home = tempfile.mkdtemp(prefix="doomtry"); self.data = self.home + "/data"; os.makedirs(self.data); os.makedirs(self.home + "/bin")
        self.port = free_port(); self.program = shlex.split(program); self.env = env
        self.sock = self.data + "/doom.sock"
        json.dump([{"source": "X", "dir": "browser", "handle": "ann", "on": True}, {"source": "Instagram", "dir": "browser", "handle": "", "on": True},
                   {"source": "X", "dir": "browser-7", "handle": "ben", "on": False}], open(self.data + "/accounts.json", "w"), indent=2)
        open(self.data + "/settings.json", "w").write('{"source":"X","auto":false,"speed":6,"muted":false,"ahead":true}')
        open(self.data + "/doom.apk", "wb").write(random.Random(3).randbytes(3_000_000))
        self.script("systemctl", f'echo "$*" >> {self.home}/started; exec true')
        self.script("systemd-run", 'while [[ $1 == --* ]]; do shift; done; exec "$@"')
        if t3: os.symlink(t3, self.home + "/.t3")
        self.w = Window(self.sock) if window else None
        self.start()

    def script(self, name, words):
        p = f"{self.home}/bin/{name}"; open(p, "w").write("#!/bin/bash\n" + words + "\n"); os.chmod(p, 0o755); return p

    def start(self):
        env = {"HOME": self.home, "PATH": self.home + "/bin:/usr/bin", "DOOM_DATA": self.data, "DOOM_BIND": "127.0.0.1", "DOOM_PORT": str(self.port), "DOOM_APP": self.home + "/bin/doom", **self.env}
        self.p = subprocess.Popen(self.program, env=env, stderr=subprocess.PIPE if not os.environ.get("LOUD") else None)
        def up():
            try: socket.create_connection(("127.0.0.1", self.port), 1).close(); return True
            except OSError: return False
        until(up)

    def stop(self):
        self.p.send_signal(signal.SIGKILL); self.p.wait()

    def end(self):
        assert self.p.poll() is None, f"the server ended: {self.p.returncode} {self.p.stderr.read()[-800:] if self.p.stderr else ''}"
        self.stop()
        if self.w: self.w.close()
        subprocess.run(["rm", "-rf", "--", self.home])

    def http(self, words):
        s = socket.create_connection(("127.0.0.1", self.port), 5); s.settimeout(6); s.sendall(words); out = b""
        while True:
            try: d = s.recv(1 << 20)
            except ConnectionResetError: break
            if not d: break
            out += d
        return out


class Phone:
    """The phone's end of a line."""
    def __init__(self, server, lane=True, session=None, conn=1, n=0, heard=0, hello=b"DOOM2\nnear\nt3\n", udp=True):
        self.at = ("127.0.0.1", server.port); self.t = socket.create_connection(self.at, 3); self.t.setsockopt(6, 1, 1)
        self.u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); self.u.connect(self.at)
        self.buf, self.lines, self.blobs, self.n, self.heard, self.dgrams, self.over = b"", [], [], n, heard, [], False
        self.session = session or f"{random.getrandbits(40):x}"; self.head = f"{self.session}.{conn}"; self.lane = False
        self.t.sendall(hello + (f"lane {self.head}\n".encode() if lane else b""))
        if lane:
            until(lambda: self.read() or self.lane)
            if udp: self.u.send(f"{self.head} {self.heard} ?\n".encode())

    def read(self):
        while select.select([self.t], [], [], 0)[0]:
            try: d = self.t.recv(1 << 20)
            except OSError: d = b""
            if not d: self.over = True; break
            self.buf += d
        while b"\n" in self.buf:
            l, rest = self.buf.split(b"\n", 1); m = re.match(rb"(?:#(\d+) )?J(\d+)$", l)
            if m:
                if len(rest) < int(m[2]): return
                self.blobs.append(rest[:int(m[2])]); rest = rest[int(m[2]):]
            self.buf = rest; l = l.decode()
            if l == "lane" and not self.lane: self.lane = True; continue
            k = re.match(r"#(\d+) (.*)", l, re.S)
            if k: assert int(k[1]) == self.heard + 1, (l, self.heard); self.heard = int(k[1]); l = k[2]
            if not m: self.lines.append(l)
        while select.select([self.u], [], [], 0)[0]:
            try: self.dgrams.append(self.u.recv(4096).decode())
            except OSError: break

    def say(self, line, tcp=True, udp=True):
        self.n += 1
        if udp: self.u.send(f"{self.head} {self.heard}\n#{self.n} {line}\n".encode())
        if tcp: self.t.sendall(f"#{self.n} {line}\n".encode())

    def states(self): self.read(); return [json.loads(l) for l in self.lines if not l.startswith('{"m"') and not l.startswith('{"g"')]
    def now(self):
        """All the changes put together."""
        out = {}
        for s in self.states(): out.update({k: v for k, v in s.items() if k != "p"}); out["p"] = s.get("p", out.get("p"))
        return out
    def close(self): self.t.close(); self.u.close()


CASES = []
def case(f): CASES.append(f); return f


@case
def web(s):
    page = s.http(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n"); assert b"Doom remote" in page and page.startswith(b"HTTP/1.1 200 OK\r\n")
    app = s.http(b"GET /doom.apk HTTP/1.1\r\n\r\n"); assert app.endswith(open(s.data + "/doom.apk", "rb").read()) and b"Content-Length: 3000000\r\n" in app
    assert s.http(b"POST /do/next HTTP/1.1\r\n\r\n").startswith(b"HTTP/1.1 404"), "a page elsewhere must not press buttons"
    assert "next" not in s.w.did
    a = s.http(b"POST /do/next HTTP/1.1\r\nX-Doom: 1\r\n\r\n"); assert s.w.state.encode() in a and s.w.did == ["next"], a[:200]
    assert s.http(b"GET /do/next HTTP/1.1\r\nX-Doom: 1\r\n\r\n").startswith(b"HTTP/1.1 404")
    s.w.close()
    v = json.loads(s.http(b"POST /do/x HTTP/1.1\r\nx-doom: 1\r\n\r\n").split(b"\r\n\r\n")[1]); assert v["open"] is False and v["speed"] == 7


@case
def commands_and_states(s):
    p = Phone(s); until(lambda: "sound" in s.w.did); until(lambda: p.states())
    for k in range(60):
        if k % 20 == 0 and k: until(lambda: s.w.did[-1] == f"c{k - 1}")
        p.say(f"c{k}", tcp=k < 40, udp=not 20 <= k < 40)
    until(lambda: s.w.did[-1] == "c59"); assert [d for d in s.w.did if d[0] == "c"] == [f"c{k}" for k in range(60)], s.w.did
    p.say("mark:ph:3"); v = json.loads(status(5)); v["marks"] = {"ph": 3}; v["heard"] = 77; s.w.say(json.dumps(v))
    until(lambda: p.now().get("o") == 77 and p.now().get("e") == 3)
    p.close(); until(lambda: "(gone)" in s.w.did)


@case
def datagrams_only_once_and_in_order(s):
    p = Phone(s); until(lambda: "sound" in s.w.did)
    line = lambda n, w: p.u.send(f"{p.head} 0\n#{n} {w}\n".encode())
    line(2, "b"); time.sleep(.05); assert "b" not in s.w.did
    line(1, "a"); line(2, "b"); line(2, "b"); line(1, "a"); until(lambda: "b" in s.w.did); time.sleep(.05)
    assert [d for d in s.w.did if d in "ab"] == ["a", "b"]
    until(lambda: p.read() or any(d.split("\n")[0].endswith(" 2") for d in p.dgrams))
    p.u.send(b"\xff\xfe\x00 1\n#3 x\n"); p.u.send(b""); p.u.send(b"#\n"); p.u.send(f"{p.session}.9 0\n#3 x\n".encode()); p.u.send(f"{p.head} 99999999999999999999999\n#3 x\n".encode()); time.sleep(.05); assert "x" not in s.w.did


@case
def what_is_lost_comes_again(s):
    p = Phone(s); until(lambda: p.states()); p.read(); p.dgrams.clear(); before = time.monotonic(); v = json.loads(s.w.state); v.update(heard=501, paused=not v["paused"]); s.w.say(json.dumps(v)); until(lambda: p.read() or [d for d in p.dgrams if '"o":501' in d])
    time.sleep(.2); p.read(); again = [d for d in p.dgrams if '"o":501' in d]; assert len(again) >= 2, "not said again"
    p.u.send(f"{p.head} {p.heard}\n".encode()); time.sleep(.05); p.read(); p.dgrams.clear(); time.sleep(.6); p.read(); assert not p.dgrams, "still said after it was heard"


@case
def a_new_connection_goes_on(s):
    p = Phone(s, session="abc"); until(lambda: "sound" in s.w.did); p.say("one"); until(lambda: "one" in s.w.did)
    q = Phone(s, session="abc", conn=2, n=p.n); until(lambda: p.read() or p.over)
    q.t.sendall(b"#1 one\n#2 two\n"); until(lambda: "two" in s.w.did); assert s.w.did.count("one") == 1
    q.t.close(); time.sleep(.1); r = Phone(s, session="abc", conn=3, n=2); r.say("three"); until(lambda: "three" in s.w.did)


@case
def a_restart_in_the_middle(s):
    p = Phone(s, session="r"); 
    for k in range(5): p.say(f"k{k}")
    until(lambda: "k4" in s.w.did); s.stop(); until(lambda: p.read() or p.over); s.start()
    q = Phone(s, session="r", conn=2, n=5); q.say("after"); until(lambda: "after" in s.w.did); q.say("more", tcp=False); until(lambda: "more" in s.w.did)
    until(lambda: q.states())


@case
def the_window_goes_and_comes(s):
    p = Phone(s); until(lambda: p.states()); old = s.w; old.close(); until(lambda: p.now()["f"] & 1 == 0)
    a = p.now(); assert a["a"] == [[0, "browser", "@ann", 1], [1, "browser", "Name not read yet", 1], [0, "browser-7", "@ben", 0]] and a["s"] == 7, a
    p.say("ig"); until(lambda: p.now()["f"] & 2); assert json.load(open(s.data + "/settings.json")) == {"source": "Instagram", "auto": False, "speed": 6, "muted": False, "ahead": True}
    p.say("mark:ph:9"); until(lambda: p.now()["e"] == 9)
    p.say("use:x:browser-7"); until(lambda: p.now()["a"][2][3] == 1); assert [x["on"] for x in json.load(open(s.data + "/accounts.json"))] == [False, True, True]
    t = time.monotonic(); s.w = Window(s.sock, json.dumps({**json.loads(status(3)), "open": True, "heard": 1234})); until(lambda: p.now()["o"] == 1234); took = time.monotonic() - t
    p.say("next"); until(lambda: "next" in s.w.did); assert took < .4, took


@case
def open_starts_it(s):
    s.w.close(); p = Phone(s); until(lambda: p.states()); p.say("open"); p.say("next"); until(lambda: os.path.exists(s.home + "/started"))
    assert open(s.home + "/started").read() == "--user start doom\n"; time.sleep(.4); s.w = Window(s.sock); until(lambda: "next" in s.w.did)
    assert s.w.did.index("open") < s.w.did.index("next"), s.w.did
    s.w.close(); time.sleep(.1)
    got = []; threading.Thread(target=lambda: got.append(s.http(b"POST /do/open HTTP/1.1\r\nx-doom: 1\r\n\r\n"))).start(); time.sleep(.3); s.w = Window(s.sock); until(lambda: got); assert s.w.state.encode() in got[0] and s.w.did[0] == "open" or "open" in s.w.did


@case
def a_finger_that_never_lifts(s):
    p = Phone(s); until(lambda: p.states()); p.say("lean:40"); until(lambda: "lean:40" in s.w.did); p.t.close(); until(lambda: "lean:0" in s.w.did)


@case
def rubbish(s):
    r = random.Random(5)
    for k in range(150):
        c = socket.create_connection(("127.0.0.1", s.port), 3)
        what = r.choice([r.randbytes(r.randrange(3000)), b"DOOM2\n" + r.randbytes(2000), b"DOOM2\nlane \nlane .\nlane a.\n#1 \n#999999999999999999999999 x\n#\n# \n", b"DOOM2\nlane q.1\n#18446744073709551615 a\n#1 b\n",
                         b"GET / HTTP/1.1\r\n" + b"a: b\r\n" * 200, b"GET " + b"/" * 9000 + b" HTTP/1.1\r\n\r\n", b"POST /do/ HTTP/1.1\r\nx-doom: 1\r\n\r\n", b"\n\n\n", b"DOOM2", b"DOOM2\nsignin\nsignin x\nsignin x a b\nsignin z 1 2\npage\nmark:\nmark::\nuse:\nlean:\n\n"])
        try: c.sendall(what)
        except OSError: pass
        if r.random() < .5: c.close()
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    for k in range(300): u.sendto(r.randbytes(r.randrange(1400)), ("127.0.0.1", s.port))
    s.w.say("no json"); s.w.say("{"); s.w.say("[]"); s.w.say('{"post":{"id":'); s.w.say('{"a":"\\"'); s.w.say("")
    p = Phone(s); p.say("fine"); until(lambda: "fine" in s.w.did); s.w.say(status(9)); until(lambda: p.now().get("o") == 9)


@case
def a_frozen_phone(s):
    slow = Phone(s); until(lambda: slow.states()); p = Phone(s); until(lambda: p.states())
    for k in range(3000): s.w.say(status(1000 + k)) if k % 10 == 0 else None
    worst = 0
    for k in range(50): t = time.monotonic(); p.say(f"z{k}"); until(lambda: f"z{k}" in s.w.did); worst = max(worst, time.monotonic() - t)
    assert worst < .1, worst


@case
def a_frozen_window(s):
    s.w.close(); s.w = Window(s.sock, frozen=True); p = Phone(s); time.sleep(.1)
    for k in range(200): p.say("next")
    t = time.monotonic(); a = s.http(b"POST /do/next HTTP/1.1\r\nx-doom: 1\r\n\r\n"); assert b'"open":false' in a and 1.5 < time.monotonic() - t < 3
    assert b"Doom remote" in s.http(b"GET / HTTP/1.1\r\n\r\n")


@case
def silence_ends_a_line(s):
    c = socket.create_connection(("127.0.0.1", s.port), 3); c.settimeout(12); assert c.recv(10) == b"", "said nothing for 10 s"


@case
def the_sign_in_page(s):
    s.script("doom", f'''echo "$@" > {s.home}/asked; echo '{{"g":{{"k":"text","s":"ig"}}}}'; printf 'J5\\nab\\nde'; printf 'J200000\\n'; head -c 200000 /dev/zero
while read -r l; do echo "$l" >> {s.home}/typed; [[ $l == cancel ]] && {{ echo '{{"g":null}}'; exit; }}; [[ $l == die ]] && exit 3; done''')
    p = Phone(s); until(lambda: p.states()); p.say("signin ig 9999 500 bob_1.x"); until(lambda: p.read() or p.blobs and len(p.blobs[-1]) == 200000)
    assert open(s.home + "/asked").read() == "signin ig 1200 500 bob_1.x\n"; g = [l for l in p.lines if l.startswith('{"g"')]; assert g == ['{"g":null}', '{"g":{"s":"ig"}}', '{"g":{"k":"text","s":"ig"}}'], g
    q = Phone(s); until(lambda: q.read() or q.blobs); q.say("page type a  b"); until(lambda: os.path.exists(s.home + "/typed") and open(s.home + "/typed").read() == "type a  b\n")
    p.say("signin x 300 300"); p.say("page cancel"); until(lambda: p.read() or p.lines[-1] == '{"g":null}'); until(lambda: q.read() or q.lines[-1] == '{"g":null}')
    p.say("signin x 300 300 no;no"); until(lambda: open(s.home + "/asked").read() == "signin x 300 300 \n"); p.say("page die"); until(lambda: p.read() or p.lines[-1] == '{"g":{"e":"The sign-in page closed","s":"x"}}')
    p.say("next"); until(lambda: "next" in s.w.did); s.w.say(status(4242)); until(lambda: p.now()["o"] == 4242)
    p.say("signin x 300 300"); until(lambda: p.read() or p.lines[-1] == '{"g":{"k":"text","s":"ig"}}'); s.stop(); s.start()
    again = Phone(s); until(lambda: again.read() or '{"g":null}' in again.lines)  # a page from before a restart is over


@case
def leftovers_go(s):
    s.stop(); [os.makedirs(f"{s.data}/{d}/x") for d in ("browser", "browser-7", "browser-8", "browser-spare", "browser-9z")]; s.start(); until(lambda: not os.path.exists(s.data + "/browser-8"))
    time.sleep(.1); assert all(os.path.exists(f"{s.data}/{d}/x") for d in ("browser", "browser-7", "browser-spare", "browser-9z"))
    s.stop(); open(s.data + "/accounts.json", "w").write("[{"); s.start(); time.sleep(.3); assert os.path.exists(s.data + "/browser-7"), "a list that can't be read must not cost an account"


def beside(old, new):
    """Two servers live the same days."""
    t3 = os.path.expanduser("~/.t3"); lines = 0
    for day in range(12):
        two = [Server(p, t3=t3) for p in (old, new)]; r = random.Random(day)
        first = status(1, r)
        for s in two: s.w.state = first
        hello = b"DOOM2\nnear\nt3\n" if day % 3 else b"DOOM2\nt3\n"
        phones = [Phone(s, hello=hello, lane=day % 2 == 0) for s in two]
        for p in phones: until(lambda: p.states() and any(l.startswith('{"m"') for l in p.lines))
        for p in phones: p.t.sendall(b"mark:ph:1\n") if not p.lane else p.say("mark:ph:1")
        for s in two: until(lambda: "mark:ph:1" in s.w.did)
        for k in range(2, 250):
            v = status(k, r)
            for s in two: s.w.say(v)
            for p in phones: until(lambda: p.read() or any(f'"o":{k}' in l for l in p.lines[-2:]))
        for s in two: s.w.close()
        for p in phones: until(lambda: p.now()["f"] & 1 == 0 and p.now()["s"] == 7)
        for c in ("ig", "use:x:browser-7", "next", "x", "use:ig:nothing"):
            for p in phones: p.t.sendall(c.encode() + b"\n") if not p.lane else p.say(c)
            time.sleep(.05)
        time.sleep(.3)
        for p in phones: p.read()
        key = lambda p: sorted(l for l in p.lines if l.startswith('{"m"')) + [l for l in p.lines if not l.startswith('{"m"') and l != '{"g":null}']  # the old one never said at joining that no sign-in page is open
        a, b = key(phones[0]), key(phones[1])
        for x, y in zip(a, b): assert x == y, f"day {day}\n old {x[:1500]}\n new {y[:1500]}"
        assert len(a) == len(b), (len(a), len(b), a[len(b):][:2], b[len(a):][:2]); lines += len(a)
        for f in ("accounts.json", "settings.json"): assert open(f"{two[0].data}/{f}").read() == open(f"{two[1].data}/{f}").read(), f
        for q in (b"GET / HTTP/1.1\r\n\r\n", b"GET /doom.apk HTTP/1.1\r\n\r\n", b"GET /x HTTP/1.1\r\n\r\n", b"POST /do/x HTTP/1.1\r\n\r\n", b"POST /do/ig HTTP/1.1\r\nx-doom: 1\r\n\r\n"):
            x, y = [s.http(q) for s in two]; assert x == y, (q, x[:600], y[:600])
        for s in two: s.end()
    print(f"equal: {lines} lines in 12 days, the files left behind, and every page")


if __name__ == "__main__":
    if sys.argv[1] == "--beside": beside(sys.argv[2], sys.argv[3]); sys.exit()
    bad = 0
    for f in CASES:
        if len(sys.argv) > 2 and sys.argv[2] not in f.__name__: continue
        s = Server(sys.argv[1])
        try: f(s); s.end(); print("ok  ", f.__name__)
        except Exception as e: bad += 1; print("BAD ", f.__name__, type(e).__name__, e, "at line", [t.lineno for t in traceback.extract_tb(e.__traceback__) if t.name == f.__name__]); s.p.kill()
    sys.exit(bad)
