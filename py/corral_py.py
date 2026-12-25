"""Corral in IPython: the Python side of a Corral session.

`corral` starts the Python console with `uv run --with ipython ipython -i py/startup.py`,
which calls activate(). Like r/corral.R, the session publishes itself for the
variables pane, Mirador and agents:

  ~/.local/state/corral/sessions/<id>/meta.json   which pane, which Python, where
  .../vars.json                                    the objects in the namespace, after every cell
  .../functions.json                               the code of your functions, when one changes
  .../plots-url                                    the figures, served with httpgd's HTTP API
  .../eval/<id>.py                                 code sent by `corral eval`

Figures are served with the same endpoints as R's httpgd (/state, /plots, /plot,
/remove, /clear), so Mirador and `corral` treat both languages alike.

Only the standard library is required; pandas, polars, pyarrow, numpy and
matplotlib are used when the session has them.

Messages follow Corral's language: CORRAL_LANG (en or es), else `language` in
~/.config/corral/config.json (what `corral config language` writes), else English.
"""

from __future__ import annotations

import ast
import atexit
import builtins
import functools
import inspect
import io
import json
import os
import platform
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import types
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

STATE_DIR = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local" / "state") / "corral"
ANSI = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
SHORT = {"pandas": "pd.", "polars": "pl.", "numpy": "np.", "pyarrow": "pa."}
HIDDEN = {"In", "Out", "exit", "quit", "get_ipython", "open", "View"}

_session: Session | None = None


# --------------------------------------------------------------------------- helpers


_lang_cache: list = [float("-inf"), "en"]


def _normalize_lang(value) -> str | None:
    value = str(value or "").strip().lower()
    if value in ("en", "english", "inglés", "ingles"):
        return "en"
    if value in ("es", "spanish", "español", "espanol"):
        return "es"
    return None


def lang() -> str:
    """"en" or "es", looked up again every couple of seconds so a switch shows up live."""
    now = time.monotonic()
    if now - _lang_cache[0] < 2:
        return _lang_cache[1]
    value = _normalize_lang(os.environ.get("CORRAL_LANG"))
    if value is None:
        config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "corral" / "config.json"
        try:
            value = _normalize_lang(json.loads(config.read_text(encoding="utf-8")).get("language"))
        except (OSError, ValueError, AttributeError):
            value = None
    _lang_cache[:] = [now, value or "en"]
    return _lang_cache[1]


def tr(en: str, es: str) -> str:
    """The text in the user's language."""
    return es if lang() == "es" else en


def write_json_atomic(path: Path, data) -> None:
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, default=str), encoding="utf-8")
    os.replace(tmp, path)


_settings: list = [None, {}]


def setting(key: str):
    """A value from Corral's config.json, read again only when the file changes."""
    path = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "corral" / "config.json"
    try:
        mtime = path.stat().st_mtime
    except OSError:
        mtime = None
    if mtime != _settings[0]:
        try:
            data = json.loads(path.read_text(encoding="utf-8")) if mtime is not None else {}
        except (OSError, ValueError):
            data = {}
        _settings[:] = [mtime, data if isinstance(data, dict) else {}]
    return _settings[1].get(key)


def pid_alive(pid) -> bool:
    """Running, and not a zombie: Linux says so in /proc. macOS has no /proc, and there
    kill(pid, 0) only says the process exists (a zombie counts as running)."""
    try:
        pid = int(pid)
    except (ValueError, TypeError):
        return False
    if pid <= 0:
        return False
    if not sys.platform.startswith("linux"):
        try:
            os.kill(pid, 0)
        except PermissionError:
            return True  # it exists, and isn't ours
        except OSError:
            return False
        return True
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return False
    return stat.rsplit(")", 1)[-1].split()[0] not in ("Z", "X")


def corral_bin() -> str | None:
    return os.environ.get("CORRAL_BIN") or shutil.which("corral")


def in_herdr() -> bool:
    return os.environ.get("HERDR_ENV") == "1"


def short_class(x) -> str:
    t = type(x)
    return SHORT.get(t.__module__.split(".")[0], "") + t.__name__


def clip(text: str, n: int = 80) -> str:
    text = " ".join(str(text).split())
    return text if len(text) <= n else text[: n - 1] + "…"


# --------------------------------------------------------------------------- objects


def is_plot(x) -> bool:
    t = type(x)
    mod = t.__module__
    if mod.startswith("plotnine") and t.__name__ == "ggplot":
        return True
    if mod.startswith("seaborn") and t.__name__ in ("FacetGrid", "PairGrid", "JointGrid"):
        return True
    return mod.startswith("matplotlib.figure") and t.__name__ in ("Figure", "SubFigure")


def plot_preview(x) -> str:
    mod = type(x).__module__.split(".")[0]
    title = ""
    try:
        if mod == "plotnine":
            title = x.labels.get("title", "") if hasattr(x.labels, "get") else ""
        else:
            fig = getattr(x, "figure", x)
            title = fig._suptitle.get_text() if getattr(fig, "_suptitle", None) else (
                fig.axes[0].get_title() if fig.axes else "")
    except Exception:
        title = ""
    return f"{mod} · {title}" if title else mod


def is_table(x) -> bool:
    t = type(x)
    mod = t.__module__.split(".")[0]
    if mod in ("pandas", "polars") and t.__name__ == "DataFrame":
        return True
    if mod == "pyarrow" and t.__name__ == "Table":
        return True
    return mod == "numpy" and t.__name__ == "ndarray" and getattr(x, "ndim", 0) == 2


def size_of(x) -> int | None:
    try:
        mod = type(x).__module__.split(".")[0]
        if mod == "pandas":
            usage = x.memory_usage(index=True, deep=False)
            return int(usage.sum()) if hasattr(usage, "sum") else int(usage)
        if mod == "polars" and hasattr(x, "estimated_size"):
            return int(x.estimated_size())
        if mod in ("numpy", "pyarrow") and hasattr(x, "nbytes"):
            return int(x.nbytes)
        return sys.getsizeof(x)
    except Exception:
        return None


# A single value that may be a secret shows no preview, in the variables pane or to an
# agent (corral vars --json): its name says so (password, token, secret, API key...), or its
# text has the shape of one (a known key's prefix, a JWT, a private key, a URL with a
# password). The same patterns as secret_name and secret_text in r/corral.R.
SECRET_NAME = re.compile(r"(?i)(pass(word|wd)?|pwd|secret(?!ar(?!n))|token|api[._-]?key|access[._-]?key|private[._-]?key|credential|bearer)")
SECRET_TEXT = re.compile(r"^(sk-|sk_live_|rk_live_|ghp_|gho_|ghs_|github_pat_|glpat-|xox[abprs]-|(AKIA|ASIA)[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,}|hf_|eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.)|-----BEGIN|://[^/?#@:\s]*:[^/?#@\s]+@")


def may_be_secret(name: str, x) -> bool:
    if SECRET_NAME.search(name):
        return True
    # A NumPy value (np.array("…"), 0-d) holds its text inside: look at that.
    if type(x).__module__ == "numpy":
        try:
            x = x.item()
        except Exception:
            return False
    if isinstance(x, bytes):
        x = x.decode("utf-8", "replace")
    return isinstance(x, str) and bool(SECRET_TEXT.search(x))


def describe(name: str, x) -> dict:
    kind, preview, size, fingerprint = "other", "", None, None
    if is_plot(x):
        kind, preview, fingerprint = "plotobj", plot_preview(x), str(id(x))
    elif is_table(x):
        kind, size = "data", size_of(x)
        preview = " × ".join(str(n) for n in x.shape)
    elif isinstance(x, (types.FunctionType, types.BuiltinFunctionType, types.MethodType, functools.partial)):
        kind = "function"
        try:
            preview = "def" + str(inspect.signature(x))
        except (TypeError, ValueError):
            preview = "def(…)"
    elif x is None or isinstance(x, (bool, int, float, complex, str, bytes)) or type(x).__module__ == "numpy" and getattr(x, "ndim", None) == 0:
        kind, size = "value", size_of(x)
        preview = tr("hidden: may be a secret", "oculto: puede ser una clave") if may_be_secret(name, x) else clip(repr(x))
    elif isinstance(x, (list, tuple, set, frozenset, dict)) or (
            type(x).__name__ in ("ndarray", "Series") and type(x).__module__.split(".")[0] in ("numpy", "pandas", "polars")):
        kind, size = "value", size_of(x)
        preview = f"{short_class(x)} [{len(x)}]"
    else:
        preview, size = short_class(x), size_of(x)
    out = {"name": name, "kind": kind, "class": short_class(x), "preview": preview,
           "size": size if kind != "plotobj" else None, "hash": fingerprint}
    # A path, whole (the preview is cut at 80): where Corral looks for the files an agent's
    # request writes outside the project (crate::elsewhere).
    if isinstance(x, (str, Path)):
        path = str(x)
        if path.startswith(("/", "~/")) and len(path) < 1000 and not may_be_secret(name, path):
            out["path"] = path
    return out


def _package_dirs() -> tuple:
    """Where Python's own modules and installed packages live."""
    import sysconfig
    paths = sysconfig.get_paths()
    dirs = {paths.get(k) for k in ("stdlib", "platstdlib", "purelib", "platlib")}
    dirs |= {sys.prefix, sys.base_prefix, sys.exec_prefix}
    return tuple(os.path.realpath(d) + os.sep for d in dirs if d)


_PACKAGE_DIRS = None


def is_yours(f) -> bool:
    """A function you wrote: defined in a cell, or in a file that isn't Python's or an
    installed package's."""
    global _PACKAGE_DIRS
    file = getattr(getattr(f, "__code__", None), "co_filename", "") or ""
    if file.startswith("<ipython-input"):
        return True
    if not file or file.startswith("<"):
        return False
    if _PACKAGE_DIRS is None:
        _PACKAGE_DIRS = _package_dirs()
    real = os.path.realpath(file)
    return not real.startswith(_PACKAGE_DIRS) and "site-packages" not in real and "dist-packages" not in real


_IMPORTS: dict = {}


def module_imports(f) -> str:
    """The import statements at the top of the file a function of yours comes from, read
    once per version of the file: what it calls by a name imported there (`from shutil
    import rmtree`, `import os as o`) is then read as what it is (crate::risk)."""
    file = getattr(getattr(f, "__code__", None), "co_filename", "") or ""
    if not file or file.startswith("<"):
        return ""
    try:
        mtime = os.path.getmtime(file)
    except OSError:
        return ""
    hit = _IMPORTS.get(file)
    if hit and hit[0] == mtime:
        return hit[1]
    try:
        with open(file, encoding="utf-8") as fh:
            text = fh.read(4_000_000)
        tree = ast.parse(text)
        lines = [ast.get_source_segment(text, n) for n in tree.body if isinstance(n, (ast.Import, ast.ImportFrom))]
        out = "\n".join(line for line in lines if line)
    except (OSError, SyntaxError, ValueError):
        out = ""
    _IMPORTS[file] = (mtime, out)
    return out


def source_of(f) -> str:
    """A function's code as the balanced profile reads it: its source, after its file's
    imports when it comes from one; "" when Python can't say."""
    try:
        source = inspect.getsource(f)
    except (OSError, TypeError):
        return ""
    imports = module_imports(f)
    return ((imports + "\n" + source) if imports else source)[:200000]


def helpers_of(roots, taken, most=200):
    """The functions of yours that `roots` call by a global name, defined in their own
    module's namespace and not in the console's (`taken`): each once, as (name, source),
    followed through what they call in turn, up to `most` of them."""
    out, seen = [], set(taken)
    todo = list(roots)
    while todo and len(out) < most:
        f = todo.pop(0)
        g = getattr(f, "__globals__", None) or {}
        codes, names = [f.__code__], []
        while codes:
            c = codes.pop()
            names.extend(c.co_names)
            codes.extend(k for k in c.co_consts if isinstance(k, types.CodeType))
        for name in names:
            x = g.get(name)
            if name in seen or not isinstance(x, types.FunctionType) or not is_yours(x):
                continue
            seen.add(name)
            source = source_of(x)
            if not source:
                continue
            out.append((name, source))
            todo.append(x)
    return out


def state_of(x):
    """What describe() shows that can change while the object stays the same one."""
    try:
        if is_plot(x):
            return object()  # titles change in place: always describe again
        t = type(x)
        mod = t.__module__.split(".")[0]
        if mod in ("pandas", "polars") and t.__name__ == "DataFrame":
            return x.shape, tuple(str(d) for d in x.dtypes)
        if mod in ("numpy", "pyarrow", "pandas", "polars"):
            shape = getattr(x, "shape", None)
            return shape, str(getattr(x, "dtype", ""))
        if isinstance(x, (list, dict, set, bytearray)):
            return len(x)
        return None  # immutable, or shown only by its class
    except Exception:
        return object()


def has_content(fig) -> bool:
    """Something drawn: a figure that only has empty axes (plt.subplots()) waits for data."""
    try:
        return bool(fig.images or fig.texts or getattr(fig, "_suptitle", None)
                    or any(ax.has_data() for ax in fig.axes))
    except Exception:
        return bool(getattr(fig, "axes", None))


def figure_of(x):
    """The matplotlib figure for a plot object, and whether we created it."""
    mod = type(x).__module__
    if mod.startswith("plotnine"):
        return x.draw(), True
    if mod.startswith("seaborn"):
        return getattr(x, "figure", None) or x.fig, False
    if hasattr(x, "savefig"):
        return x, False
    if hasattr(x, "get_figure"):
        return x.get_figure(), False
    name = short_class(x)
    raise TypeError(tr(f"{name} is not a plot", f"{name} no es un gráfico"))


# --------------------------------------------------------------------------- plots (httpgd's API)


class PlotServer:
    """Rendered figures behind httpgd's endpoints, on 127.0.0.1 with a token."""

    def __init__(self, session: Session) -> None:
        self.session = session
        self.pages: list[dict] = []
        self.next_id = 0
        self.upid = 0
        self.lock = threading.Lock()
        self.token = secrets.token_urlsafe(12)
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self.httpd.daemon_threads = True
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.httpd.server_address[1]}/live?token={self.token}"
        for folder in (session.dir, STATE_DIR):
            (folder / "plots-url").write_text(self.url + "\n")

    def state(self) -> dict:
        return {"upid": self.upid, "hsize": len(self.pages), "active": True}

    @staticmethod
    def render(fig) -> tuple[bytes, bytes | None]:
        png = io.BytesIO()
        fig.savefig(png, format="png", dpi=144, bbox_inches="tight", facecolor=fig.get_facecolor())
        svg = io.BytesIO()
        try:
            fig.savefig(svg, format="svg", bbox_inches="tight", facecolor=fig.get_facecolor())
            svg_bytes = svg.getvalue() if svg.tell() < 4_000_000 else None  # huge scatter plots: PNG only
        except Exception:
            svg_bytes = None
        # savefig leaves the figure marked as changed; only real changes should redraw it.
        fig.stale = False
        return png.getvalue(), svg_bytes

    def add(self, fig) -> str:
        png, svg = self.render(fig)
        with self.lock:
            pid = str(self.next_id)
            self.next_id += 1
            self.pages.append({"id": pid, "png": png, "svg": svg})
            self.upid += 1
            first = len(self.pages) == 1 and self.next_id == 1
        if first:
            self.session.first_plot()
        return pid

    def update(self, pid: str, fig) -> bool:
        """Draw a figure again over its page (like adding to a plot in R's httpgd)."""
        png, svg = self.render(fig)
        with self.lock:
            for page in self.pages:
                if page["id"] == pid:
                    page.update(png=png, svg=svg)
                    self.upid += 1
                    return True
        return False

    def has(self, pid: str | None) -> bool:
        with self.lock:
            return pid is not None and any(p["id"] == pid for p in self.pages)

    def number(self, pid: str) -> int:
        with self.lock:
            return next((i + 1 for i, p in enumerate(self.pages) if p["id"] == pid), 0)

    def find(self, query: dict) -> int | None:
        with self.lock:
            if "id" in query:
                return next((i for i, p in enumerate(self.pages) if p["id"] == query["id"][0]), None)
            try:
                i = int(query.get("index", ["-1"])[0])
            except ValueError:
                return None
            i = i if i >= 0 else len(self.pages) + i
            return i if 0 <= i < len(self.pages) else None

    def _handler(self):
        server = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):  # quiet
                pass

            def _send(self, code: int, body: bytes, ctype: str) -> None:
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

            def _json(self, data) -> None:
                self._send(200, json.dumps(data).encode(), "application/json")

            def do_GET(self) -> None:
                url = urlparse(self.path)
                query = parse_qs(url.query)
                given = (query.get("token", [""])[0], self.headers.get("X-HTTPGD-TOKEN") or "")
                # In constant time, so how long a refusal takes says nothing about the token.
                if not any(secrets.compare_digest(g.encode(), server.token.encode()) for g in given):
                    return self._send(401, b"token", "text/plain")
                path = url.path.rstrip("/")
                if path == "/state":
                    return self._json(server.state())
                if path == "/plots":
                    with server.lock:
                        plots = [{"id": p["id"]} for p in server.pages]
                    return self._json({"state": server.state(), "plots": plots})
                if path == "/plot":
                    i = server.find(query)
                    if i is None:
                        return self._send(404, b"no plot", "text/plain")
                    page = server.pages[i]
                    if query.get("renderer", ["svg"])[0].startswith("svg") and page["svg"]:
                        return self._send(200, page["svg"], "image/svg+xml")
                    return self._send(200, page["png"], "image/png")
                if path in ("/remove", "/clear"):
                    with server.lock:
                        if path == "/clear":
                            server.pages.clear()
                        else:
                            i = None
                            if "id" in query:
                                i = next((k for k, p in enumerate(server.pages) if p["id"] == query["id"][0]), None)
                            else:
                                try:
                                    i = int(query.get("index", ["-1"])[0])
                                    i = i if i >= 0 else len(server.pages) + i
                                except ValueError:
                                    i = None
                            if i is not None and 0 <= i < len(server.pages):
                                del server.pages[i]
                        server.upid += 1
                    return self._json(server.state())
                if path in ("", "/live"):
                    text = tr("Corral (Python): the plots are shown in Mirador.", "Corral (Python): los graficos se ven en Mirador.")
                    return self._send(200, text.encode(), "text/plain; charset=utf-8")
                self._send(404, b"not found", "text/plain")

        return Handler

    def close(self) -> None:
        try:
            self.httpd.shutdown()
        except Exception:
            pass


# --------------------------------------------------------------------------- session


def _clean_temp() -> None:
    """Temporary folders (View() tables) of Python consoles that ended without
    closing, a crash for instance, go away; the name says whose they were."""
    for d in Path(tempfile.gettempdir()).glob("corral-py-*"):
        parts = d.name.split("-")
        try:
            if d.stat().st_uid != os.getuid():
                continue
            if len(parts) > 3 and parts[2].isdigit():
                if pid_alive(parts[2]):
                    continue
            elif time.time() - d.stat().st_mtime < 2 * 86400:
                continue  # named before the process was in it: only once it's two days old
            shutil.rmtree(d, ignore_errors=True)
        except OSError:
            pass


# --------------------------------------------------------------------------- checkpoints
#
# Objects that outlive a crash. After a cell that changed an object, a forked
# copy of this Python writes the objects that changed to
# <state>/checkpoints/py-<session>/, one pickle each, while you keep working:
# the prompt only waits for the fork (a few ms, more with more memory in use),
# and a cell that changed nothing costs nothing. Once a minute the copy also
# looks at every object, for changes made in place. One copy at a time. When
# Python ends because you closed it (exit, Ctrl+D, corral close) the checkpoint
# goes; if it ends any other way, the next Python in this project imports the
# modules again and loads the objects back.

CHECKPOINTS = STATE_DIR / "checkpoints"

try:
    import cloudpickle as _pickler  # functions and classes defined in the session too
except ImportError:
    import pickle as _pickler


def _checkpoint_every() -> float:
    try:
        return float(os.environ.get("CORRAL_CHECKPOINT_EVERY") or 60) or 60
    except ValueError:
        return 60


def _checkpoint_max_bytes() -> float:
    try:
        mb = float(setting("checkpoint_max_mb") or 1024)
    except (TypeError, ValueError):
        mb = 1024
    return (mb if mb > 0 else 1024) * 2**20


def session_id() -> str:
    """This console's id: its herdr pane and process, as its folder and checkpoint are named."""
    pane = os.environ.get("HERDR_PANE_ID", "")
    return (re.sub(r"[^A-Za-z0-9._-]", "-", pane) if pane else "pid") + f"-{os.getpid()}"


def keep_plots(old: Path, new: Path) -> int:
    """At startup, from the checkpoint that comes back: its figures (those it had kept
    from an earlier crash, then its own, in order) move to this session's checkpoint,
    into kept/ as k0001.png/.svg and so on, the newest 30. Mirador and the terminal's
    viewer show them before this session's own. How many came along."""
    stems = []
    for d in (old / "kept", old / "plots"):
        if not d.is_dir():
            continue
        found = {f.stem for f in d.iterdir() if f.suffix in (".png", ".svg")}
        order = sorted(found) if d.name == "kept" else sorted(found, key=lambda x: int(x) if x.isdigit() else -1)
        stems += [d / x for x in order]
    stems = stems[-30:]
    if not stems:
        return 0
    dest = new / "kept"
    dest.mkdir(parents=True, exist_ok=True, mode=0o700)
    for i, stem in enumerate(stems, 1):
        for ext in (".png", ".svg"):
            src = stem.with_suffix(ext)
            if src.exists():
                os.replace(src, dest / f"k{i:04d}{ext}")
    return len(stems)


class Checkpoints:
    def __init__(self, session) -> None:
        self.session = session
        self.dir = CHECKPOINTS / f"py-{session.id}"
        self.pid = os.getpid()
        self.child = None
        self.sigs: dict | None = None
        self.full_at = time.time()
        # A figure added, drawn over or removed since the last copy: the next one writes them.
        self.plots_dirty = (self.dir / "kept").is_dir()

    def collected(self) -> bool:
        """No copy is being written: the last one, if any, has finished."""
        if self.child is not None:
            try:
                done, _ = os.waitpid(self.child, os.WNOHANG)
            except ChildProcessError:
                done = self.child
            if done == 0:
                return False
            self.child = None
        return True

    def drop(self) -> None:
        """Checkpoints turned off while this Python runs: its copy goes at the next cell
        (once a copy being written has finished), not when it closes; turned on again,
        the next copy is a whole one, figures included."""
        if not self.dir.is_dir() or not self.collected():
            return
        shutil.rmtree(self.dir, ignore_errors=True)
        self.sigs = None
        self.plots_dirty = True

    def after(self, sigs: dict, names: list, modules: dict) -> None:
        """After each cell: start a copy when something changed (or a minute went by),
        unless the last one is still writing; then it waits for the next cell."""
        if setting("checkpoints") == "off":
            self.drop()
            return
        if not self.collected():
            return
        now = time.time()
        full = now - self.full_at > _checkpoint_every()
        old = self.sigs or {}
        changed = [n for n, v in sigs.items() if old.get(n) != v]
        plots = self.plots_dirty
        if not full and not plots and not changed and old.keys() == sigs.keys() and self.sigs is not None:
            return
        if full:
            self.full_at = now
        self.sigs = dict(sigs)
        self.plots_dirty = False
        import warnings
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")  # "multi-threaded, fork() may deadlock": the copy only pickles and writes
            pid = os.fork()
        if pid == 0:
            try:
                self.write(set(changed), full, names, modules)
                if plots:
                    self.write_plots()
                # Checkpoints turned off while it wrote, after its console may have ended
                # and the cleanup run: the copy goes with what it wrote.
                if setting("checkpoints") == "off":
                    shutil.rmtree(self.dir, ignore_errors=True)
            finally:
                os._exit(0)
        self.child = pid

    def write(self, changed: set, full: bool, names: list, modules: dict) -> None:
        """In the forked copy: write what changed, by hash, then the index."""
        import hashlib
        try:
            if setting("checkpoints") == "off":
                return  # turned off since this copy started: no folder at all
            self.dir.mkdir(parents=True, exist_ok=True, mode=0o700)
            closed = self.dir / "closed"
            if closed.exists():
                return
            # A sensitive session's objects come back sensitive. corral_sensitive() sets
            # and lifts this mark at once; here it is only ever added, so a race can only
            # leave it on.
            if (self.session.dir / "sensitive").exists():
                (self.dir / "sensitive").write_text("1\n")
            index_path = self.dir / "index.json"
            try:
                old = json.loads(index_path.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                old = {}
            objects = old.get("objects") or {}
            skipped = {k: v for k, v in (old.get("skipped") or {}).items() if k in names}
            for n in [n for n in objects if n not in names]:
                (self.dir / objects.pop(n)["file"]).unlink(missing_ok=True)
            numbers = [int(o["file"][1:6]) for o in objects.values() if o.get("file", "")[1:6].isdigit()]
            last = max(numbers, default=0)
            limit = _checkpoint_max_bytes()
            ns = self.session.shell.user_ns
            for n in names:
                if not full and n not in changed and (n in objects or n in skipped):
                    continue
                x = ns.get(n)
                drop = lambda: (self.dir / objects.pop(n)["file"]).unlink(missing_ok=True) if n in objects else None
                size = getattr(x, "nbytes", None)
                if isinstance(size, int) and size > limit:
                    drop()
                    skipped[n] = "size"
                    continue
                try:
                    data = _pickler.dumps(x, protocol=5)
                except Exception:
                    drop()
                    skipped[n] = type(x).__name__  # a connection, a lock, a generator…
                    continue
                if len(data) > limit:
                    drop()
                    skipped[n] = "size"
                    continue
                digest = hashlib.blake2b(data, digest_size=16).hexdigest()
                if objects.get(n, {}).get("hash") == digest:
                    continue
                file = objects.get(n, {}).get("file")
                if not file:
                    last += 1
                    file = f"o{last:05d}.pkl"
                tmp = self.dir / (file + ".tmp")
                tmp.write_bytes(data)
                os.replace(tmp, self.dir / file)
                objects[n] = {"file": file, "hash": digest}
                skipped.pop(n, None)
            if closed.exists() or setting("checkpoints") == "off":
                shutil.rmtree(self.dir, ignore_errors=True)
                return
            write_json_atomic(index_path, {
                "lang": "python", "pid": self.pid, "session": self.session.id, "cwd": os.getcwd(),
                "updated": time.time(), "modules": modules, "objects": objects, "skipped": skipped,
            })
        except Exception:
            pass

    def write_plots(self) -> None:
        """In the forked copy, after the objects: the figures this Python drew, so a crash
        doesn't take them. They are already drawn (PNG, and SVG unless huge), so this only
        writes them: one file per figure in <checkpoint>/plots/, named by its id (the id
        Mirador sees), rewritten when the figure was drawn over, the newest 30. Files of
        figures no longer in the history go."""
        import hashlib
        try:
            if setting("checkpoints") == "off" or not self.dir.is_dir():
                return  # turned off, or the objects' copy found it closed: no folder made here
            d = self.dir / "plots"
            d.mkdir(parents=True, exist_ok=True, mode=0o700)
            pages = list(self.session.plots.pages)[-30:]  # the copy has no other threads: no lock
            live = {p["id"] for p in pages}
            for f in d.iterdir():
                if f.suffix in (".png", ".svg") and f.stem not in live:
                    f.unlink(missing_ok=True)
            digests_path = d / "digests.json"
            try:
                digests = json.loads(digests_path.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                digests = {}
            digests = {k: v for k, v in digests.items() if k in live}
            for p in pages:
                digest = hashlib.blake2b(p["png"], digest_size=16).hexdigest()
                if digests.get(p["id"]) == digest and (d / f"{p['id']}.png").exists():
                    continue
                for ext, data in ((".png", p["png"]), (".svg", p.get("svg"))):
                    target = d / f"{p['id']}{ext}"
                    if data is None:
                        target.unlink(missing_ok=True)
                        continue
                    tmp = d / f"{p['id']}{ext}.tmp"
                    tmp.write_bytes(data)
                    os.replace(tmp, target)
                digests[p["id"]] = digest
            write_json_atomic(digests_path, digests)
        except Exception:
            pass

    def close(self) -> None:
        shutil.rmtree(self.dir, ignore_errors=True)

    @staticmethod
    def restore(shell) -> bool:
        """At startup: the newest checkpoint of a Python in this project that ended
        without being closed comes back, modules first. True when that session was
        marked sensitive: the new one must be too."""
        if not CHECKPOINTS.is_dir():
            return False
        if setting("checkpoints") == "off":
            # Off: nothing comes back, and no copy stays once its console has ended,
            # closed or not, Python's or R's. Each folder is named after its console's pid.
            for d in CHECKPOINTS.iterdir():
                m = re.search(r"-(\d+)$", d.name)
                if (d / "closed").exists() or not (m and pid_alive(m.group(1))):
                    shutil.rmtree(d, ignore_errors=True)
            return False
        best = None
        for d in CHECKPOINTS.iterdir():
            if (d / "closed").exists():
                shutil.rmtree(d, ignore_errors=True)
                continue
            try:
                idx = json.loads((d / "index.json").read_text(encoding="utf-8"))
            except (OSError, ValueError):
                # Never got its index (kept figures only, say): gone after a week too.
                try:
                    if time.time() - d.stat().st_mtime > 7 * 86400:
                        shutil.rmtree(d, ignore_errors=True)
                except OSError:
                    pass
                continue
            if pid_alive(idx.get("pid")):
                continue
            if time.time() - float(idx.get("updated") or 0) > 7 * 86400:
                shutil.rmtree(d, ignore_errors=True)  # a week old: nobody is coming back for it
                continue
            if idx.get("lang") != "python" or idx.get("cwd") != os.getcwd():
                continue
            if best is None or idx["updated"] > best[1]["updated"]:
                best = (d, idx)
        if best is None:
            return False
        d, idx = best
        sensitive = (d / "sensitive").exists()
        import importlib
        import pickle
        ns = shell.user_ns
        for name, module in (idx.get("modules") or {}).items():
            try:
                ns[name] = importlib.import_module(module)
            except Exception:
                pass
        back = []
        for name, o in (idx.get("objects") or {}).items():
            try:
                ns[name] = pickle.loads((d / o["file"]).read_bytes())
                back.append(name)
            except Exception:
                pass
        try:
            plots = keep_plots(d, CHECKPOINTS / f"py-{session_id()}")
        except Exception:
            plots = 0
        shutil.rmtree(d, ignore_errors=True)
        when = time.strftime("%Y-%m-%d %H:%M", time.localtime(float(idx["updated"])))
        shown = ", ".join(back[:8]) + (", …" if len(back) > 8 else "")
        if back or not plots:
            print(tr(f"[corral] Restored {len(back)} objects from the Python that ended without being closed ({when}): {shown}.",
                     f"[corral] Restauré {len(back)} objetos del Python que terminó sin que lo cerraran ({when}): {shown}."))
        if plots and back:
            print(tr(f"[corral] And its {plots} figures, first in Mirador (ctrl+b f).",
                     f"[corral] Y sus {plots} gráficos, primero en Mirador (ctrl+b f)."))
        elif plots:
            # Only figures came back (no objects): one line says so.
            print(tr(f"[corral] Restored {plots} figures from the Python that ended without being closed ({when}), first in Mirador (ctrl+b f).",
                     f"[corral] Restauré {plots} gráficos del Python que terminó sin que lo cerraran ({when}), primero en Mirador (ctrl+b f)."))
        left = idx.get("skipped") or {}
        if left:
            mb = int(_checkpoint_max_bytes() / 2**20)
            why = lambda r: tr(f"over {mb} MB", f"de más de {mb} MB") if r == "size" else r
            print(tr("[corral] Not kept: ", "[corral] No se conservaron: ") + ", ".join(f"{n} ({why(r)})" for n, r in left.items()) + ".")
        if sensitive:
            print(tr("[corral] That session was marked sensitive, and so is this one: agents need your approval and only see the structure of results.",
                     "[corral] Esa sesión estaba marcada como sensible, y esta también: los agentes necesitan tu aprobación y solo ven la estructura de los resultados."))
        return sensitive


# ---- facts about each agent's request, for the audit log (corral eval records them)
#
# Measured here, so they hold whatever the code called: whether it drew random numbers
# from Python's or numpy's global generator (their state moved; 0.05 ms to compare, 0.2 ms
# for the request that imports numpy; a numpy Generator of its own, default_rng(), isn't
# seen), whether a seed had been set in this session by then (random.seed, np.random.seed,
# torch.manual_seed…, by name, in a cell typed here or a request), and the packages
# imported since the last request, with their versions. The standard library, and what
# IPython and Corral bring, aren't listed.

SEED_CALLS = {"seed", "manual_seed", "set_seed"}
NOT_LISTED = {"IPython", "jedi", "parso", "prompt_toolkit", "pygments", "traitlets", "matplotlib_inline",
              "cloudpickle", "stack_data", "executing", "asttokens", "pure_eval", "wcwidth", "decorator",
              "pexpect", "ptyprocess", "comm", "corral_py", "corral_mpl", "startup"}


def sets_seed(code: str) -> bool:
    """Whether code calls a function that sets a seed, by its name: read only when the
    word is there (a 300-line cell takes 4 ms to read, one without it nothing)."""
    if "seed" not in code:
        return False
    try:
        tree = ast.parse(code)
    except (SyntaxError, ValueError):  # IPython's own syntax (%magic): by its text
        return bool(re.search(r"\b(?:seed|manual_seed|set_seed)\s*\(", code))
    for node in ast.walk(tree):
        if isinstance(node, ast.Call):
            f = node.func
            name = f.attr if isinstance(f, ast.Attribute) else f.id if isinstance(f, ast.Name) else None
            if name in SEED_CALLS:
                return True
    return False


# ---- checks: each assert an agent's request runs, recorded with whether it held
#
# While a request runs, its code is rewritten before it runs (an IPython AST transformer):
# each `assert test, "label"` stays as it is, inside a try that tells Corral whether it
# held, so it fails and says what Python says. Its label is the message, or the
# condition. Code keeps plain asserts, so it runs the same anywhere, with Corral or
# without. A function the request defines keeps telling, in later requests; asserts in a
# module it imports or a script it runs aren't rewritten.

class _Checked:
    """The asserts a request ran: the first 100, then how many more held and failed, and
    the last one that failed, since an unhandled failure ends the request."""

    MAX = 100

    def __init__(self) -> None:
        self.rows: list[tuple[str, bool]] = []
        self.more = [0, 0]
        self.last_failed: str | None = None

    def add(self, label: str, ok: bool) -> None:
        if len(self.rows) < self.MAX:
            self.rows.append((label, ok))
            return
        self.more[0 if ok else 1] += 1
        if not ok:
            self.last_failed = label

    def status(self) -> dict | None:
        rows = self.rows + ([(self.last_failed, False)] if self.last_failed is not None else [])
        if not rows:
            return None
        out: dict = {"label": [r[0] for r in rows], "ok": [r[1] for r in rows]}
        held, failed = self.more[0], self.more[1] - (self.last_failed is not None)
        if held or failed:
            out["more"] = {"held": held, "failed": failed}
        return out


_checking: _Checked | None = None


def _corral_check(label: str, ok: bool) -> None:
    """What a rewritten assert calls: kept only while a request runs."""
    if _checking is not None:
        _checking.add(label, ok)


# On builtins, so a function from an earlier request still finds it after %reset.
builtins._corral_check = _corral_check


class _Checks(ast.NodeTransformer):
    def visit_Assert(self, node):
        self.generic_visit(node)
        msg = node.msg
        # Its message when it is plain text, else its condition: code, never a value.
        label = msg.value if isinstance(msg, ast.Constant) and isinstance(msg.value, str) and msg.value.strip() else ast.unparse(node.test)
        tell = lambda ok: ast.Expr(ast.Call(ast.Name("_corral_check", ast.Load()),  # noqa: E731
                                            [ast.Constant(label[:300]), ast.Constant(ok)], []))
        held = ast.Try(body=[node],
                       handlers=[ast.ExceptHandler(ast.Name("AssertionError", ast.Load()), None, [tell(False), ast.Raise()])],
                       orelse=[tell(True)], finalbody=[])
        return ast.fix_missing_locations(ast.copy_location(held, node))


def rng_state() -> dict:
    """The state of Python's and, once imported, numpy's global random generators, by
    name. numpy's with its cached Gaussian: a draw can take only that one."""
    import random
    state = {"random": random.getstate()}
    np = sys.modules.get("numpy")
    if np is not None:
        try:
            s = np.random.get_state()
            state["numpy"] = (s[1].tobytes(), s[2], s[3], s[4])
        except Exception:
            pass
    return state


def rng_drew(before: dict, after: dict) -> bool:
    """Whether a request drew random numbers, from two rng_state(): a generator there both
    times if its state moved. numpy's, imported by the request (pandas imports it), if it
    is no longer where a RandomState() made now starts: importing seeds the global one the
    same way, so the import alone isn't a draw, and a draw right after it is. The first
    word of the key too, since the position comes back after 624 words and the key doesn't."""
    if any(name in after and after[name] != state for name, state in before.items()):
        return True
    if "numpy" in after and "numpy" not in before:
        try:
            fresh = sys.modules["numpy"].random.RandomState().get_state()
            key, pos, has_gauss, _ = after["numpy"]
            return (key[:fresh[1].itemsize], pos, has_gauss) != (fresh[1][:1].tobytes(), fresh[2], fresh[3])
        except Exception:
            return False
    return False


class Session:
    def __init__(self, shell) -> None:
        self.shell = shell
        self.pane = os.environ.get("HERDR_PANE_ID", "")
        self.id = session_id()
        self.dir = STATE_DIR / "sessions" / self.id
        self.dir.mkdir(parents=True, exist_ok=True)
        self.started = time.time()
        # Where it started: a project's security profile follows the session even if it moves.
        self.started_in = os.getcwd()
        self.cwd = ""
        _clean_temp()
        self.tmp = Path(tempfile.mkdtemp(prefix=f"corral-py-{os.getpid()}-"))
        self.rendered: dict[int, str] = {}  # figures sent during this cell: id(figure) -> plot id
        self.pages_before = 0
        self.described: dict[str, tuple] = {}  # name -> (object, state_of, description)
        self.vars_written = False
        self.functions = {}  # name -> (function, its code object, its source)
        self.functions_written = False
        self.plots_rev = None
        self.plots = PlotServer(self)
        self.checkpoints = Checkpoints(self)
        self.seeded = False
        # What was imported before your first cell is IPython's and Corral's.
        self.reported: set[str] | None = None
        self.machinery = {n.split(".")[0] for n in list(sys.modules)}
        self.write_meta()
        atexit.register(self.close)

    def newly_loaded(self) -> dict | None:
        """The packages imported since the last request, with their versions, as columns;
        the first time, Python's own version and everything imported until then."""
        first = self.reported is None
        if first:
            self.reported = set()
        tops = {n.split(".")[0] for n in list(sys.modules)}
        std = getattr(sys, "stdlib_module_names", set())
        new = sorted(n for n in tops - self.reported - NOT_LISTED - std
                     if not n.startswith("_") and (not first or n not in self.machinery or n in ("numpy", "pandas", "pyarrow", "duckdb", "polars")))
        self.reported |= set(new)
        names, versions = (["Python"], [platform.python_version()]) if first else ([], [])
        for n in new:
            v = getattr(sys.modules.get(n), "__version__", None)
            if isinstance(v, str) and v:
                names.append(n)
                versions.append(v)
        return {"name": names, "version": versions} if names else None

    # ---- registry

    def write_meta(self) -> None:
        self.cwd = os.getcwd()
        write_json_atomic(self.dir / "meta.json", {
            "id": self.id, "pid": os.getpid(), "lang": "python",
            "pane_id": self.pane or None,
            "workspace_id": os.environ.get("HERDR_WORKSPACE_ID") or None,
            "python_version": platform.python_version(), "executable": sys.executable,
            "cwd": self.cwd, "started_in": self.started_in, "started": self.started, "sql": self.sql_available(),
        })

    def sql_available(self) -> bool:
        """SQL needs duckdb. Looked up, not imported, and once: `corral context` tells
        agents whether SQL works in this session."""
        if getattr(self, "_sql", None) is None:
            import importlib.util
            self._sql = importlib.util.find_spec("duckdb") is not None
        return self._sql

    def snapshot(self) -> None:
        if os.getcwd() != self.cwd:
            self.write_meta()
        ns = self.shell.user_ns
        hidden = set(getattr(self.shell, "user_ns_hidden", {}))
        # Describing is skipped for objects seen before and unchanged in shape, and
        # the file is only rewritten when something changed. The cache holds the
        # object itself, so a freed id cannot be mistaken for the old value.
        cache = self.described
        out, seen, changed = [], set(), False
        sigs, modules = {}, {}
        for name in sorted(ns):
            if name.startswith("_") or name in HIDDEN or name in hidden:
                continue
            x = ns[name]
            if isinstance(x, types.ModuleType):
                modules[name] = x.__name__
                continue
            seen.add(name)
            state = state_of(x)
            sigs[name] = (id(x), None if type(state) is object else state)
            hit = cache.get(name)
            if hit is not None and hit[0] is x and hit[1] == state:
                out.append(hit[2])
                continue
            try:
                d = describe(name, x)
            except Exception:
                d = {"name": name, "kind": "other", "class": type(x).__name__,
                     "preview": "", "size": None, "hash": None}
            cache[name] = (x, state, d)
            out.append(d)
            changed = True
        gone = [name for name in cache if name not in seen]
        for name in gone:
            del cache[name]
        if changed or gone or not self.vars_written:
            write_json_atomic(self.dir / "vars.json", {"updated": time.time(), "vars": out})
            self.vars_written = True
        try:
            self.write_functions(ns, hidden)
        except Exception:
            pass
        try:  # after the variables pane: this may fork
            self.checkpoints.after(sigs, sorted(seen), modules)
        except Exception:
            pass

    def write_functions(self, ns, hidden) -> None:
        """The code of your functions in the namespace (defined in a cell, or imported from
        a file of yours, not a package's), for the balanced profile: a request that uses
        one is judged by what that function does, as it is here, whatever its name
        (crate::risk). Each one's source read once, and again only when it changes; the
        file is rewritten only when one changed."""
        found, changed = {}, not self.functions_written
        for name, x in list(ns.items()):
            if name.startswith("_") or name in HIDDEN or name in hidden or not isinstance(x, types.FunctionType):
                continue
            if not is_yours(x):
                continue
            hit = self.functions.get(name)
            if hit is not None and hit[0] is x and hit[1] is x.__code__:
                found[name] = hit
                continue
            found[name] = (x, x.__code__, source_of(x))
            changed = True
        if set(found) != set(self.functions):
            changed = True
        if changed:
            # What a function in the namespace calls from its own file's (`from helpers
            # import refresh`, whose refresh() calls connect_db() there): followed too,
            # under the name it calls it by, unless the namespace has one of its own.
            listed = [{"name": n, "code": found[n][2]} for n in sorted(found)]
            names = set(found)
            for name, code in helpers_of([found[n][0] for n in sorted(found)], names):
                listed.append({"name": name, "code": code})
            # The cache only once the file is written: one that couldn't be (a full disk)
            # is tried again at the next snapshot.
            write_json_atomic(self.dir / "functions.json", {"updated": time.time(), "functions": listed})
            self.functions_written = True
        self.functions = found

    # ---- cells

    def before_cell(self, info=None) -> None:
        if not self.seeded:
            try:
                self.seeded = sets_seed(getattr(info, "raw_cell", "") or "")
            except Exception:
                pass
        self.rendered.clear()
        self.pages_before = len(self.plots.pages)

    def after_cell(self, result=None) -> None:
        t0 = time.perf_counter()
        try:
            self._after_cell(result)
        finally:
            # CORRAL_TIMING=<file>: how long this keeps the prompt waiting, in ms (for measuring Corral).
            timing = os.environ.get("CORRAL_TIMING")
            if timing:
                with open(timing, "a") as f:
                    f.write(f"{1000 * (time.perf_counter() - t0):.3f}\n")

    def _after_cell(self, result) -> None:
        try:
            self.flush_figures()
            # Mirador waits for this file to change instead of asking every second and a half.
            rev = (self.plots.upid, len(self.plots.pages))
            if rev != self.plots_rev:
                self.plots_rev = rev
                (self.dir / "plots-rev").write_text(f"{rev[0]} {rev[1]}")
                self.checkpoints.plots_dirty = True  # the next checkpoint keeps them
            # Variables holding a figure that has a page: Enter on them shows that drawing.
            drawn = {}
            for name, value in list(self.shell.user_ns.items()):
                if name.startswith("_") or not is_plot(value) or type(value).__module__.startswith("plotnine"):
                    continue
                pid = getattr(getattr(value, "figure", None) or value, "_corral_page", None)
                if self.plots.has(pid):
                    drawn[str(id(value))] = pid
            value = getattr(result, "result", None)
            if value is not None and is_plot(value) and len(self.plots.pages) > self.pages_before:
                drawn[str(id(value))] = self.plots.pages[-1]["id"]
            if drawn:
                self.remember(drawn)
        except Exception:
            pass
        try:
            self.snapshot()
        except Exception:
            pass

    # ---- figures

    def add_figure(self, fig, force: bool = False) -> str | None:
        """Show a figure in Mirador: a new page the first time, the same page when it changed.

        The page is remembered on the figure itself, so adding a title or a legend
        in a later line redraws that plot instead of making another one.
        """
        if id(fig) in self.rendered and not force:
            return self.rendered[id(fig)]
        pid = getattr(fig, "_corral_page", None)
        if self.plots.has(pid):
            if force or fig.stale:
                self.plots.update(pid, fig)
        else:
            pid = self.plots.add(fig)
            fig._corral_page = pid
        self.rendered[id(fig)] = pid
        return pid

    def flush_figures(self, close_all: bool = False) -> None:
        """Send the open pyplot figures that have something drawn to Mirador.

        The current figure stays open, so the next lines can keep adding to it
        (like Positron); older ones are closed. plt.show() closes them all.
        """
        plt = sys.modules.get("matplotlib.pyplot")
        if plt is None:
            return
        from matplotlib._pylab_helpers import Gcf
        active = Gcf.get_active()
        for manager in list(Gcf.get_all_fig_managers()):
            fig = manager.canvas.figure
            if has_content(fig):
                self.add_figure(fig)
            if close_all or manager is not active:
                plt.close(fig)

    def remember(self, pairs: dict[str, str]) -> None:
        """Which drawing each plot object made (by id), so the variables pane can show it again."""
        f = self.dir / "plotobj-map.json"
        try:
            drawn = json.loads(f.read_text())
        except (OSError, ValueError):
            drawn = {}
        drawn.update(pairs)
        write_json_atomic(f, drawn)

    def first_plot(self) -> None:
        if os.environ.get("CORRAL_OPEN_PLOTS", "1") == "0" or not in_herdr():
            return
        corral = corral_bin()
        if corral:
            env = dict(os.environ, CORRAL_SESSION=self.id)
            subprocess.Popen([corral, "_plot-ready"], env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)

    def close(self) -> None:
        # Python closed on purpose: the session and its checkpoint go (a crash skips this).
        self.plots.close()
        self.checkpoints.close()
        shutil.rmtree(self.dir, ignore_errors=True)
        shutil.rmtree(self.tmp, ignore_errors=True)
        # Then what jobs kept for this console (rs/src/kept.rs), when there is any: of two
        # consoles that close at once, the last one to look sees no other open.
        corral = corral_bin()
        if corral and any(STATE_DIR.glob("jobs/*/kept")):
            try:
                subprocess.Popen([corral, "_kept", "closed", "python", self.id, self.started_in], stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            except OSError:
                pass


# --------------------------------------------------------------------------- what the user and agents call


def corral_sensitive(on: bool = True) -> None:
    """Mark this session sensitive: every request from an agent waits for your approval,
    and the agent sees only whether it worked and the shape of the objects, never values.
    It lasts until this Python ends, or comes back with the objects after a crash;
    corral_sensitive(False) lifts it."""
    session = _require()
    flag = session.dir / "sensitive"
    mark = session.checkpoints.dir / "sensitive"
    if on:
        session.dir.mkdir(parents=True, exist_ok=True)
        flag.write_text("1\n")
        if session.checkpoints.dir.is_dir():
            mark.write_text("1\n")
        print(tr("Sensitive session: agents need your approval for each request and only see the structure of results, not values.",
                 "Sesión sensible: los agentes necesitan tu aprobación en cada petición y solo ven la estructura de los resultados, no los valores."))
    else:
        flag.unlink(missing_ok=True)
        mark.unlink(missing_ok=True)
        print(tr("This session is no longer marked sensitive.", "Esta sesión ya no está marcada como sensible."))


def corral_kept(name: str | None = None, job: str | None = None):
    """An object that `corral run --keep` saved as its job ended, a new copy each time;
    with no name, what there is. corral says which job's it is and where, or why there is
    none (rs/src/kept.rs), so R and Python answer the same."""
    __tracebackhide__ = True
    session = _require()
    if name is not None and not isinstance(name, str):
        raise TypeError(tr('corral_kept() takes the name of an object, as text: corral_kept("fit")',
                           'corral_kept() lleva el nombre de un objeto, como texto: corral_kept("modelo")'))
    corral = corral_bin()
    if not corral:
        raise RuntimeError(tr("`corral` is not on the PATH", "`corral` no está en el PATH"))
    words = [w for w in (name, job if name is not None else None) if w is not None]
    run = subprocess.run([corral, "_kept", "python", session.id, *words], stdin=subprocess.DEVNULL, capture_output=True)
    said = [line.split("\t", 1) for line in run.stdout.decode("utf-8", "replace").splitlines() if "\t" in line]

    def of(what: str) -> list:
        return [text for k, text in said if k == what]

    if of("error"):
        raise LookupError(of("error")[0])
    for note in of("note"):
        print(note)
    if name is None:
        return None
    if len(of("file")) != 1:
        raise RuntimeError(tr("corral didn't answer", "corral no respondió"))
    with open(of("file")[0], "rb") as f:
        x = _pickler.load(f)
    if of("warn"):
        import warnings
        for text in of("warn"):
            warnings.warn(text, stacklevel=2)
    return x


# --------------------------------------------------------------------------- SQL

# SQL runs in this session, on DuckDB: your DataFrames are tables under their own
# names, and each result is a DataFrame here (sql_result, or the name a
# `-- name: x` line gives it). duckdb is imported with the first query, so a
# session that never runs SQL doesn't pay for it.
_sql = None
_sql_ours: set[str] = set()
# The SQL results of the agent's request running now (corral eval); None otherwise.
_sql_seen: list | None = None
_SQL_NAME = re.compile(r"^\s*--\s*name:\s*([A-Za-z_][A-Za-z0-9_]*)", re.M)
_SQL_WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
_SQL_COMMENT = re.compile(r"--[^\n]*|/\*.*?\*/", re.S)
_SQL_ROWS = {"SELECT", "PRAGMA", "EXPLAIN", "CALL"}


def _sql_connection():
    global _sql
    if _sql is None:
        try:
            import duckdb
        except ImportError:
            # net: text
            raise RuntimeError(tr("SQL needs duckdb in this Python: uv add duckdb (or pip install duckdb)",
                                  "SQL necesita duckdb en este Python: uv add duckdb (o pip install duckdb)")) from None
        _sql = duckdb.connect()
    return _sql


def _sql_register(con, ns: dict, text: str) -> None:
    """The DataFrames a statement names become views of DuckDB's, without a copy.
    A DuckDB table of the same name keeps its name."""
    words = set(_SQL_WORD.findall(_SQL_COMMENT.sub(" ", text)))
    names = [w for w in words if w in ns and (is_table(ns[w]) or type(ns[w]).__name__ == "LazyFrame")]
    if not names:
        return
    own = {r[0] for r in con.execute("SELECT table_name FROM duckdb_tables()").fetchall()}
    for w in names:
        if w in own and w not in _sql_ours:
            continue
        con.register(w, ns[w])
        _sql_ours.add(w)


def _sql_frame(rel):
    """A result as the DataFrames this session uses: pandas, else polars, else pyarrow."""
    if "polars" in sys.modules and "pandas" not in sys.modules:
        return rel.pl()
    for kind in ("df", "pl"):
        try:
            return getattr(rel, kind)()
        except (ImportError, ModuleNotFoundError):
            continue
    # A pyarrow Table (since duckdb 2, .arrow() is a stream of batches).
    if hasattr(rel, "fetch_arrow_table"):
        return rel.fetch_arrow_table()
    t = rel.arrow()
    return t.read_all() if hasattr(t, "read_all") else t


def _arrow_text(t) -> str:
    """The first rows of a pyarrow Table as an aligned table, as pandas would print them."""
    cols = t.column_names
    rows = [[("" if v is None else str(v)) for v in r.values()] for r in t.to_pylist()]
    widths = [max([len(c)] + [len(r[i]) for r in rows]) for i, c in enumerate(cols)]
    lines = ["  ".join(c.rjust(w) for c, w in zip(cols, widths))]
    lines += ["  ".join(v.rjust(w) for v, w in zip(r, widths)) for r in rows]
    return "\n".join(lines)


def _sql_note(con, name: str, x) -> None:
    """What an agent gets with each SQL result besides its first rows: its columns, with
    the types a next query sees in this session, and a fingerprint of all its rows that
    doesn't depend on their order, so a check can run the query again and compare. Only
    during an agent's request (corral eval), so your own queries never pay for it; DuckDB
    reads the DataFrame in place, 25 ms for 10 million rows of pandas, 60 of polars. A
    result DuckDB can't read gets none."""
    if _sql_seen is None or len(_sql_seen) >= 20:
        return
    view = "corral__fingerprint"
    try:
        con.register(view, x)
        try:
            cols = con.execute(f"DESCRIBE {view}").fetchall()
            rows, fingerprint = con.execute(
                "SELECT count(*), format('{:016x}', (coalesce(sum(hash(r)), 0) % 18446744073709551616)::UBIGINT) "
                f"FROM {view} r").fetchall()[0]
        finally:
            con.unregister(view)
    except Exception:
        return
    _sql_seen.append({"name": name, "rows": rows, "columns": [c[0] for c in cols],
                      "types": [c[1] for c in cols], "fingerprint": fingerprint})


def corral_sql(query: str, name: str | None = None):
    """Run SQL in this session with DuckDB. Its DataFrames are tables by name; the
    last result becomes a DataFrame (sql_result, or `name`, or `-- name: x`)."""
    __tracebackhide__ = True
    session = _require()
    con = _sql_connection()
    import duckdb
    ns = session.shell.user_ns
    start = time.perf_counter()
    last = None
    last_name = None
    kept = {}
    try:
        for st in duckdb.extract_statements(query):
            text = st.query
            if not _SQL_COMMENT.sub("", text).strip():
                continue
            _sql_register(con, ns, text)
            if st.type.name in _SQL_ROWS:
                rel = con.sql(text)
                if rel is None:
                    continue
                last = _sql_frame(rel)
                m = _SQL_NAME.search(text)
                last_name = m.group(1) if m else None
                if last_name:
                    ns[last_name] = last
                    kept[last_name] = last
            else:
                con.execute(text)
    except Exception:
        # What earlier statements kept stays in the session, so the agent hears of it.
        if _sql_seen is not None:
            for k, v in kept.items():
                _sql_note(con, k, v)
        raise
    secs = time.perf_counter() - start
    took = f"{secs * 1000:.0f} ms" if secs < 1 else f"{secs:.1f} s"
    if last is None:
        print(f"# {tr('done', 'listo')} · {took}")
        return None
    target = name or last_name or "sql_result"
    ns[target] = last
    kept[target] = last
    if _sql_seen is not None:
        for k, v in kept.items():
            _sql_note(con, k, v)
    n = last.num_rows if hasattr(last, "num_rows") else len(last)
    print(_arrow_text(last.slice(0, 10)) if hasattr(last, "num_rows") else last.head(10))
    rows = tr("row", "fila") if n == 1 else tr("rows", "filas")
    print(f"# {n:,} {rows} · {took} → {target}")
    return None


def View(x, title: str | None = None, mirador: bool = False) -> None:
    """Open a table (pandas, polars, pyarrow, a 2-D numpy array) in Corral's table viewer,
    or in Mirador, in the browser, with mirador=True."""
    session = _require()
    if title is None:
        title = next((k for k, v in session.shell.user_ns.items() if v is x and not k.startswith("_")),
                     short_class(x))
    path = write_table(x, session.tmp)
    corral = corral_bin()
    if not corral:
        raise RuntimeError(tr("`corral` is not on the PATH", "`corral` no está en el PATH"))
    args = [corral, "view", str(path), "--title", str(title), "--session", session.id, "--temp"]
    if mirador:
        args.append("--mirador")
    if in_herdr() or mirador:
        subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
    else:
        subprocess.run(args)


def write_table(x, folder: Path) -> Path:
    stamp = f"{time.strftime('%H%M%S')}-{secrets.token_hex(3)}"
    t = type(x)
    mod = t.__module__.split(".")[0]
    if mod == "polars":
        if t.__name__ == "LazyFrame":
            x = x.collect()
        if t.__name__ == "Series":
            x = x.to_frame()
        f = folder / f"{stamp}.parquet"
        x.write_parquet(f)
        return f
    if mod == "pyarrow":
        import pyarrow.parquet as pq
        f = folder / f"{stamp}.parquet"
        pq.write_table(x, f)
        return f
    if mod != "pandas":
        try:
            import pandas as pd
        except ImportError:
            raise TypeError(tr("View() needs a pandas, polars or pyarrow DataFrame",
                               "View() necesita un DataFrame de pandas, polars o pyarrow")) from None
        x = pd.DataFrame(x)
    elif t.__name__ == "Series":
        x = x.to_frame()
    # Keep a meaningful index (names, dates) as a column.
    if type(x.index).__name__ != "RangeIndex" or x.index.name:
        x = x.reset_index()
    x.columns = [str(c) for c in x.columns]
    f = folder / f"{stamp}.parquet"
    try:
        x.to_parquet(f, index=False)
    except Exception:  # no pyarrow/fastparquet, or types parquet can't hold
        f = folder / f"{stamp}.csv"
        x.to_csv(f, index=False)
    return f


def show_plot(obj) -> None:
    """Draw a plot object again for Mirador (Enter on it in the variables pane)."""
    session = _require()
    fig, created = figure_of(obj)
    session.rendered.pop(id(fig), None)
    pid = session.add_figure(fig, force=True)
    if pid is not None:
        session.remember({str(id(obj)): pid})
    if created:
        plt = sys.modules.get("matplotlib.pyplot")
        if plt:
            plt.close(fig)


class _Tee(io.TextIOBase):
    def __init__(self, stream, sink) -> None:
        self.stream, self.sink = stream, sink

    def write(self, s: str) -> int:
        self.stream.write(s)
        if self.sink is not None:  # something may keep this stream after the eval ends
            self.sink.write(ANSI.sub("", s))
        return len(s)

    def flush(self) -> None:
        self.stream.flush()
        if self.sink is not None:
            self.sink.flush()

    def isatty(self) -> bool:
        return self.stream.isatty()

    @property
    def encoding(self):
        return getattr(self.stream, "encoding", "utf-8")

    def fileno(self) -> int:
        return self.stream.fileno()


def frame_shapes(shell) -> dict:
    """What a request changed in the data: the shape of each table in the namespace
    (pandas or polars DataFrame, pyarrow Table, 2-D numpy array) and which object it is,
    read before and after an agent's code. Tables keep their shape, so no data is read,
    and it runs only for an agent's request, never after your own commands."""
    hidden = set(getattr(shell, "user_ns_hidden", {}))
    out = {}
    for name, x in list(shell.user_ns.items()):
        if name.startswith("_") or name in HIDDEN or name in hidden or not is_table(x):
            continue
        try:
            out[name] = ([int(n) for n in x.shape][:2], id(x))
        except (TypeError, ValueError, AttributeError):
            out[name] = None  # still there, so it must not read as removed or new
    return out


def shape_changes(before: dict, after: dict) -> dict | None:
    """A table whose shape changed, that appeared or went away, or that was replaced by
    another of the same shape; at most 50, as columns, the way R writes them. One whose
    shape couldn't be read, before or after, is left out."""
    unread = {n for s in (before, after) for n, v in s.items() if v is None}
    names = [n for n in sorted((set(before) | set(after)) - unread) if before.get(n) != after.get(n)][:50]
    if not names:
        return None
    dim = lambda s, n, i: s[n][0][i] if n in s else None  # noqa: E731
    return {"name": names,
            "rows_before": [dim(before, n, 0) for n in names], "cols_before": [dim(before, n, 1) for n in names],
            "rows_after": [dim(after, n, 0) for n in names], "cols_after": [dim(after, n, 1) for n in names]}


def corral_eval(rid: str) -> None:
    """Run code sent by `corral eval` in this namespace, echoed, and record the outcome."""
    session = _require()
    folder = session.dir / "eval"
    path = lambda ext: folder / f"{rid}{ext}"  # noqa: E731
    if not path(".py").exists():
        return
    global _sql_seen
    status = {"status": "ok", "error": None, "warnings": []}
    shapes = None
    rng = None

    def done() -> None:
        if shapes is not None:
            try:
                changes = shape_changes(shapes, frame_shapes(session.shell))
                if changes:
                    status["changes"] = changes
            except Exception:
                pass
        try:
            if rng is not None and rng_drew(rng, rng_state()):
                status["random"] = "seeded" if session.seeded else "unseeded"
            loaded = session.newly_loaded()
            if loaded:
                status["loaded"] = loaded
        except Exception:
            pass
        status["finished"] = time.time()
        write_json_atomic(path(".json"), status)

    try:
        deadline = float(path(".deadline").read_text())
    except (OSError, ValueError):
        deadline = None
    if deadline and time.time() > deadline:
        print(tr("# corral eval: the request expired before it started; it did not run",
                 "# corral eval: la petición venció antes de empezar; no se ejecutó"))
        status["status"] = "expired"
        return done()

    code = path(".py").read_text(encoding="utf-8")
    try:
        shapes = frame_shapes(session.shell)
    except Exception:
        shapes = None
    try:
        rng = rng_state()
        # A seed set in this request counts from here: the code is read for it before it runs.
        session.seeded = session.seeded or sets_seed(code)
    except Exception:
        rng = None
    print("# corral eval")
    # Control or invisible characters can hide part of the echoed code: corral eval
    # then writes the code out with them shown, and this prints it first.
    if path(".shown").exists():
        print(tr("# corral eval: this code has control or invisible characters; written out, it says:",
                 "# corral eval: este código tiene caracteres de control o invisibles; escrito tal cual, dice:"))
        for line in path(".shown").read_text(encoding="utf-8").splitlines():
            print("#   " + line)
    with open(path(".out"), "w", encoding="utf-8") as sink:
        out, err = sys.stdout, sys.stderr
        tees = _Tee(out, sink), _Tee(err, sink)
        sys.stdout, sys.stderr = tees
        try:
            _sql_seen = []
            for i, line in enumerate(code.rstrip("\n").splitlines()):
                cont = i > 0 and (not line.strip() or line[:1] in " \t)]}" or line.lstrip().startswith(
                    ("else", "elif", "except", "finally", "case ")))
                print(("... " if cont else ">>> ") + line)
            # Its warnings, for the audit log, as Python still shows them.
            import warnings
            show = warnings.showwarning

            def record(message, category, filename, lineno, file=None, line=None):
                status["warnings"].append(f"{category.__name__}: {message}")
                show(message, category, filename, lineno, file, line)

            warnings.showwarning = record
            global _checking
            _checking = _Checked()
            # Rewritten only when it has one: 0.7 ms for 60 lines, nothing without.
            checks = _Checks()
            if "assert" in code:
                session.shell.ast_transformers.append(checks)
            try:
                result = session.shell.run_cell(code, store_history=False)
            finally:
                warnings.showwarning = show
                if checks in session.shell.ast_transformers:
                    session.shell.ast_transformers.remove(checks)
                checked = _checking.status() if _checking is not None else None
                if checked:
                    status["checks"] = checked
                _checking = None
            error = result.error_before_exec or result.error_in_exec
            if error is not None:
                status["status"] = "error"
                status["error"] = f"{type(error).__name__}: {error}"
        finally:
            sys.stdout.flush()
            sys.stdout, sys.stderr = out, err
            for tee in tees:
                tee.sink = None
            # Off whatever happened (Ctrl+C as it starts, say): your own queries never pay for it.
            if _sql_seen:
                status["sql"] = _sql_seen
            _sql_seen = None
    done()


def flush_figures() -> None:
    """plt.show(): the figures go to Mirador and are closed."""
    if _session:
        _session.flush_figures(close_all=True)


def _require() -> Session:
    if _session is None:
        raise RuntimeError(tr("Corral is not active in this Python", "Corral no está activo en este Python"))
    return _session


# --------------------------------------------------------------------------- start


def activate(shell=None) -> None:
    global _session
    if _session is not None:
        print(tr("Corral is already active in this session.", "Corral ya está activo en esta sesión."))
        return
    if shell is None:
        try:
            from IPython import get_ipython
            shell = get_ipython()
        except ImportError:
            shell = None
    if shell is None:
        print(tr("Corral needs IPython: corral opens it with `uv run --with ipython ipython`.",
                 "Corral necesita IPython: corral lo abre con `uv run --with ipython ipython`."))
        return

    # IPython takes the startup script's folder off sys.path when the script ends,
    # and matplotlib imports corral_mpl later: keep this folder on the path.
    sys.path.append(os.path.dirname(os.path.abspath(__file__)))

    # Figures go to Mirador; set before matplotlib is imported, or switch now.
    os.environ["MPLBACKEND"] = "module://corral_mpl"
    if "matplotlib.pyplot" in sys.modules:
        sys.modules["matplotlib.pyplot"].switch_backend("module://corral_mpl")

    sensitive = Checkpoints.restore(shell)
    _session = Session(shell)
    if sensitive:
        (_session.dir / "sensitive").write_text("1\n")
    shell.events.register("pre_run_cell", _session.before_cell)
    shell.events.register("post_run_cell", _session.after_cell)

    # A figure as the last value of a cell goes to Mirador; the console says which.
    def figure_text(fig, p, cycle):
        pid = _session.add_figure(fig)
        n = _session.plots.number(pid) if pid is not None else 0
        p.text(tr(f"<Figure in Mirador{f' (plot {n})' if n else ''}>", f"<Figure en Mirador{f' (gráfico {n})' if n else ''}>"))

    try:
        shell.display_formatter.formatters["text/plain"].for_type_by_name("matplotlib.figure", "Figure", figure_text)
    except Exception:
        pass

    helpers = {"View": View, "corral_sensitive": corral_sensitive, "corral_sql": corral_sql, "corral_kept": corral_kept,
               "_corral_eval": corral_eval, "_corral_show": show_plot}
    shell.user_ns.update(helpers)
    shell.user_ns_hidden.update(helpers)
    _session.snapshot()
    venv = os.environ.get("VIRTUAL_ENV") or (sys.prefix if sys.prefix != sys.base_prefix else "")
    where = f" · {Path(venv).name}" if venv and "/.cache/" not in venv else ""
    version = platform.python_version()
    print(tr(f"Corral active · Python {version}{where}", f"Corral activo · Python {version}{where}"))
