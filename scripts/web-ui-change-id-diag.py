#!/usr/bin/env python3
"""Manual diagnostic: does a rename in the Drive web UI raise change_id on every ancestor?

Usage: python3 -I scripts/web-ui-change-id-diag.py <path to the mode-600 .env file>

The .env file holds HM_TEST_ACCOUNT, HM_TEST_PASSWORD, HM_TEST_BASE_URL, HM_TEST_CERT_SHA256.
The script creates /mydrive/hm-diag-<16 hex>/1/2/3/4/5/rename-me.txt, samples the file, every
ancestor and the My Drive root every 5 s, asks you to rename the file in the web UI, keeps
sampling for 180 s after you press Enter, prints a table, then deletes the folder
(permanent=false) and logs out. Credentials, sid and synotoken are never printed.
"""
import hashlib
import http.client
import json
import secrets
import ssl
import sys
import threading
import time
import urllib.parse
import uuid

OLD_NAME = "rename-me.txt"
NEW_NAME = "renamed-in-web-ui.txt"
INTERVAL = 5
AFTER_ENTER = 180
FIELDS = ["change_id", "max_id", "sync_id", "version_id", "modified_time", "change_time"]


def load_env(path):
    env = {}
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line.startswith("export "):
                line = line[len("export "):]
            if "=" in line and not line.startswith("#"):
                key, value = line.split("=", 1)
                env[key.strip()] = value.strip().strip("'\"")
    return env


class Nas:
    """HTTPS to the NAS, pinned to the leaf certificate's SHA-256 (like the live tests)."""

    def __init__(self, env):
        self.base = urllib.parse.urlparse(env["HM_TEST_BASE_URL"])
        self.pin = "".join(c for c in env["HM_TEST_CERT_SHA256"] if c in "0123456789abcdefABCDEF").lower()
        self.ctx = ssl.create_default_context()
        self.ctx.check_hostname = False
        self.ctx.verify_mode = ssl.CERT_NONE

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPSConnection(self.base.hostname, self.base.port or 443, context=self.ctx, timeout=60)
        try:
            conn.connect()
            if hashlib.sha256(conn.sock.getpeercert(binary_form=True)).hexdigest() != self.pin:
                raise SystemExit("certificate does not match HM_TEST_CERT_SHA256")
            conn.request(method, path, body=body, headers=headers or {})
            return json.loads(conn.getresponse().read())
        finally:
            conn.close()


class Session:
    def __init__(self, nas, env):
        self.nas = nas
        for _ in range(3):
            form = {"api": "SYNO.API.Auth", "version": "6", "method": "login", "account": env["HM_TEST_ACCOUNT"],
                    "passwd": env["HM_TEST_PASSWORD"], "session": "SynologyDrive", "format": "sid",
                    "enable_syno_token": "yes"}
            r = nas.request("POST", "/webapi/entry.cgi", urllib.parse.urlencode(form),
                            {"Content-Type": "application/x-www-form-urlencoded"})
            if not r.get("success"):
                raise SystemExit(f"login failed: error {r.get('error', {}).get('code')}")
            self.sid, self.token = r["data"]["sid"], r["data"]["synotoken"]
            if self.call("get", 3, {"path": "/mydrive"}).get("success"):
                return
            self.logout()
        raise SystemExit("no valid session after 3 logins")

    def _post(self, query, body, content_type):
        query["_sid"] = self.sid
        headers = {"X-SYNO-TOKEN": self.token, "Content-Type": content_type}
        return self.nas.request("POST", "/webapi/entry.cgi?" + urllib.parse.urlencode(query), body, headers)

    def call(self, method, version, params, api="SYNO.SynologyDrive.Files"):
        body = urllib.parse.urlencode({k: json.dumps(v) for k, v in params.items()})
        return self._post({"api": api, "method": method, "version": str(version)}, body,
                          "application/x-www-form-urlencoded")

    def upload(self, path, content):
        boundary = uuid.uuid4().hex
        parts = [f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
                 for k, v in {"path": path, "type": "file", "conflict_action": "version"}.items()]
        parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="blob"\r\n'
                     f'Content-Type: application/octet-stream\r\n\r\n'.encode() + content + b"\r\n")
        parts.append(f"--{boundary}--\r\n".encode())
        query = {"api": "SYNO.SynologyDrive.Files", "method": "upload", "version": "2",
                 "modified_time": json.dumps(int(time.time()))}
        return self._post(query, b"".join(parts), f"multipart/form-data; boundary={boundary}")

    def logout(self):
        form = {"api": "SYNO.API.Auth", "version": "6", "method": "logout", "session": "SynologyDrive",
                "_sid": self.sid}
        r = self.nas.request("POST", "/webapi/entry.cgi", urllib.parse.urlencode(form),
                             {"Content-Type": "application/x-www-form-urlencoded"})
        return bool(r.get("success"))


def data(r, what):
    if not r.get("success"):
        raise RuntimeError(f"{what} failed: {r.get('error')}")
    return r.get("data")


def wait_task(session, started):
    task = started.get("async_task_id")
    for _ in range(120):
        if not task:
            return
        r = session.call("get", 1, {"task_id": task}, api="SYNO.SynologyDrive.Tasks")
        if r.get("success") and r["data"].get("status") == "finished":
            return
        time.sleep(0.5)


class Sampler(threading.Thread):
    def __init__(self, session, nodes):
        super().__init__(daemon=True)
        self.session, self.nodes = session, nodes
        self.rows, self.stop, self.lock = [], threading.Event(), threading.Lock()

    def sample(self):
        row = {"wall": time.time()}
        for label, path in self.nodes:
            r = self.session.call("get", 3, {"path": path})
            row[label] = ({f: r["data"].get(f) for f in FIELDS + ["name", "parent_id", "removed"]} if r.get("success")
                          else {"error": (r.get("error") or {}).get("code")})
        with self.lock:
            self.rows.append(row)

    def run(self):
        next_at = time.time()
        while not self.stop.is_set():
            self.sample()
            next_at += INTERVAL
            self.stop.wait(max(0.0, next_at - time.time()))


def cell(v):
    if "error" in v:
        return f"ERR {v['error']}"
    return "/".join(str(v[f]) for f in FIELDS)


def print_table(rows, labels, enter_at):
    print("\nEach cell: change_id/max_id/sync_id/version_id/modified_time/change_time. "
          "Rows are printed when any value changed. t is seconds after Enter.")
    prev = None
    for row in rows:
        key = {label: row[label] for label in labels}
        if prev is not None and key == prev and row is not rows[-1]:
            continue
        prev = key
        t = row["wall"] - enter_at if enter_at else 0.0
        stamp = time.strftime("%H:%M:%S", time.localtime(row["wall"]))
        f = row["file"]
        print(f"\n{stamp} t={t:+7.1f}s  file name: {f.get('name', '?')}  parent_id: {f.get('parent_id')}  "
              f"removed: {f.get('removed')}")
        for label in labels:
            print(f"  {label:>6}: {cell(row[label])}")


def verdict(rows, enter_at):
    first = rows[0]
    gone = next((r for r in rows if any(v.get("removed") for k, v in r.items() if k != "wall")), None)
    if gone is not None:
        print(f"\nVERDICT R: an item of the test tree is in the recycle bin since "
              f"{time.strftime('%H:%M:%S', time.localtime(gone['wall']))}. The tree was deleted during the run; "
              "the result says nothing about the rename.")
        return
    renamed = next((r for r in rows if r["file"].get("name") == NEW_NAME), None)
    if renamed is None:
        print("\nVERDICT A: the file never got the new name in this account's My Drive.")
        print("The web UI rename did not reach this tree. Check which account the web UI used.")
        return
    bumped = next((r for r in rows if r["root"].get("change_id") != first["root"].get("change_id")), None)
    print(f"\nfile renamed: first seen {time.strftime('%H:%M:%S', time.localtime(renamed['wall']))} "
          f"(t={renamed['wall'] - enter_at:+.1f}s)")
    if bumped is None:
        print("VERDICT C: the file was renamed, but the My Drive root change_id never changed. "
              "The Key assumption is broken for web UI renames.")
    else:
        print(f"VERDICT B: root change_id changed at {time.strftime('%H:%M:%S', time.localtime(bumped['wall']))} "
              f"(t={bumped['wall'] - enter_at:+.1f}s, {bumped['wall'] - renamed['wall']:+.1f}s after the rename was seen).")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    env = load_env(sys.argv[1])
    nas = Nas(env)
    session = Session(nas, env)
    name = f"hm-diag-{secrets.token_hex(8)}"
    folder = None
    sampler = None
    try:
        folder = data(session.call("create", 2, {"path": f"/mydrive/{name}", "type": "folder"}), "create")["file_id"]
        levels = [folder]
        for n in range(1, 6):
            created = session.call("create", 2, {"path": f"id:{levels[-1]}/{n}", "type": "folder"})
            levels.append(data(created, "create level")["file_id"])
        file_id = data(session.upload(f"id:{levels[5]}/{OLD_NAME}", b"x"), "upload")["file_id"]
        nodes = [("root", "/mydrive"), ("top", f"id:{folder}")]
        nodes += [(str(i), f"id:{levels[i]}") for i in range(1, 6)] + [("file", f"id:{file_id}")]
        labels = [label for label, _ in nodes]

        sampler = Sampler(session, nodes)
        sampler.start()
        print(f"""
=== Manual step in the Synology Drive web UI ===
1. Sign in to the Drive web UI with the test account (the HM_TEST_ACCOUNT in your .env).
   Do not use another account. Use the same NAS as HM_TEST_BASE_URL.
2. Open My Drive > {name} > 1 > 2 > 3 > 4 > 5.
   If you cannot see {name} in My Drive, stop here: the web UI uses another account.
3. Note the clock time. Rename "{OLD_NAME}" to "{NEW_NAME}". Change nothing else:
   do not open, preview, move, star or label the file (opening it also calls Files update).
4. Come back here and press Enter. The script samples for {AFTER_ENTER} s more, prints a table,
   then deletes /mydrive/{name}.
""", flush=True)
        input()
        enter_at = time.time()
        print(f"Enter at {time.strftime('%H:%M:%S')}. Sampling for {AFTER_ENTER} s...", flush=True)
        time.sleep(AFTER_ENTER)
        sampler.stop.set()
        sampler.join()

        fresh = Session(nas, env)
        root_fresh = fresh.call("get", 3, {"path": "/mydrive"}).get("data", {}).get("change_id")
        listed = fresh.call("list", 2, {"path": f"id:{levels[5]}"}).get("data", {}).get("items", [])
        print(f"\nNew session after {AFTER_ENTER} s: root change_id {root_fresh}; "
              f"level 5 lists {[i['name'] for i in listed]}")
        print(f"new session logout: {fresh.logout()}")

        print_table(sampler.rows, labels, enter_at)
        verdict(sampler.rows, enter_at)
    finally:
        if sampler is not None:
            sampler.stop.set()
            sampler.join()
        if folder is not None:
            r = session.call("delete", 2, {"files": [f"id:{folder}"], "permanent": False})
            if r.get("success"):
                wait_task(session, r["data"])
            names = [i["name"] for i in
                     session.call("list", 2, {"path": "/mydrive", "limit": 1000}).get("data", {}).get("items", [])]
            print(f"\ncleanup: /mydrive/{name} deleted: {name not in names}")
        print(f"logout: {session.logout()}")


if __name__ == "__main__":
    main()
