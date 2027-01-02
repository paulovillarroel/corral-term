"""How `corral verify` (rs/src/verify.rs) and `corral run` (rs/src/jobs.rs) run a Python
script.

    python verify.py <script> <result.json> [args…]

It runs the script as `python script.py args…` would, in a fresh Python that Corral started
(for corral verify, in a copy of the project): as __main__, with its folder first on
sys.path and sys.argv as python sets it. With VERIFY_INLINE, the script holds code given
to the command, and runs as `python -c` would: the working folder is first on sys.path,
and sys.argv[0] is -c. Meanwhile it records what corral eval records about an agent's request
(corral_py, whose code it uses):
  - each assert the script runs and whether it held, the script's code rewritten as
    corral_py rewrites a request's;
  - its warnings;
  - whether it drew random numbers, and whether a seed was set (before the first draw,
    for Python's random module, which is there before the script);
  - the packages imported, with their versions, and Python's;
  - the shape of the objects the script leaves: each one's type, a data frame's rows,
    columns and their types, an array's shape, a collection's length; no values;
  - with VERIFY_PATHS (corral run), the whole paths its variables hold, where Corral looks
    for what it wrote outside the project;
  - with VERIFY_KEEP (corral run --keep), the objects it names, saved in the kept folder
    next to the result, for the console's corral_kept();
  - with VERIFY_QUERIES (corral run), what it asks databases, as it asks it (corral_queries).
With VERIFY_CHECKS, a folder of checks a reviewer proposed (corral review), each file
runs after the script, on its own, in a process forked for it, so what one changes no
other sees: whether it held (no exception), and its message if not.
It writes them to <result.json> in the shape corral_py's request outcome has, so Corral
reads it the same way.
"""

import ast
import json
import os
import platform
import sys
import traceback
import types
import warnings

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
import corral_py  # noqa: E402

corral_queries = None
if os.environ.get("VERIFY_QUERIES"):
    import corral_queries  # noqa: E402

sys.path.remove(here)


def loaded() -> dict:
    """The packages imported, with their versions, and Python's first."""
    std = getattr(sys, "stdlib_module_names", set())
    names, versions = ["Python"], [platform.python_version()]
    for n in sorted({m.split(".")[0] for m in list(sys.modules)} - std - corral_py.NOT_LISTED - {"corral_py", "corral_queries"}):
        v = getattr(sys.modules.get(n), "__version__", None)
        if not n.startswith("_") and isinstance(v, str) and v:
            names.append(n)
            versions.append(v)
    return {"name": names, "version": versions}


def shape(name: str, v) -> dict:
    """An object by its shape alone, 60 columns of a data frame's."""
    item = {"name": name, "class": type(v).__name__}
    try:
        size = getattr(v, "shape", None)
        schema = getattr(v, "schema", None)
        if hasattr(v, "columns") and hasattr(v, "dtypes") and isinstance(size, tuple) and len(size) == 2:
            cols = list(v.columns)[:60]
            kinds = dict(schema) if isinstance(schema, dict) or hasattr(schema, "items") else None
            item["rows"], item["cols"] = int(size[0]), int(size[1])
            item["columns"] = [{"name": str(c), "type": str(kinds[c] if kinds is not None else v.dtypes[c])} for c in cols]
        elif isinstance(size, tuple):
            item["dim"] = [int(d) for d in size]
        elif hasattr(v, "__len__"):
            item["length"] = len(v)
    except Exception:
        pass
    return item


def save_kept(names: list, folder: str, namespace: dict) -> list:
    """The objects corral run --keep names, each in a file of its own, kept/<n>.pkl,
    written whole or not at all: its shape, or why it isn't there."""
    out = []
    for i, name in enumerate(names, 1):
        if name not in namespace:
            out.append({"why": "missing"})
            continue
        path = os.path.join(folder, f"{i}.pkl")
        try:
            with open(path + ".tmp", "wb") as f:
                corral_py._pickler.dump(namespace[name], f, protocol=5)
            os.replace(path + ".tmp", path)
            out.append(shape(name, namespace[name]))
        except Exception as e:  # noqa: BLE001 - what it can't save is what it reports
            try:
                os.remove(path + ".tmp")
            except OSError:
                pass
            out.append({"why": "error", "error": f"{type(e).__name__}: {e}"})
    return out


def shapes(namespace: dict) -> list:
    """The objects the script leaves: the first 50."""
    out = []
    for name in sorted(namespace):
        v = namespace[name]
        if name.startswith("_") or isinstance(v, (types.ModuleType, types.FunctionType, type, types.BuiltinFunctionType)):
            continue
        if len(out) >= 50:
            break
        out.append(shape(name, v))
    return out


def paths(namespace: dict) -> list:
    """The whole paths the script's variables hold, each a string or a Path, as corral_py
    gives them for a session's (vars.json), and here the hidden ones (_x) too."""
    out: list = []
    for name in sorted(namespace):
        v = namespace[name]
        text = str(v) if isinstance(v, (str, os.PathLike)) else ""
        if not name.startswith("__") and text.startswith(("/", "~/")) and len(text) < 1000 and "\n" not in text and text not in out:
            out.append(text)
    return out[:200]


def check_once(code: str, name: str, namespace: dict):
    """One check run: None when it held, else its exception, as a line."""
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            exec(compile(code, name, "exec"), dict(namespace))
    except BaseException as e:  # noqa: BLE001 - a check's failure is what it reports
        return f"{type(e).__name__}: {e}" if str(e) else type(e).__name__
    return None


def run_checks(folder: str, namespace: dict) -> dict:
    """A reviewer's checks, after the script: each on its own, in a forked process, so a
    list it appends to or a data frame it changes in place is as the script left it for
    the next one. Where there is no fork, in a copy of the namespace."""
    files = sorted(f for f in os.listdir(folder) if f.endswith(".py"))
    ids, oks, whys = [], [], []
    for f in files:
        print(f"\n# Check {f[:-3]} (corral review)", flush=True)
        with open(os.path.join(folder, f), encoding="utf-8") as fh:
            code = fh.read()
        if hasattr(os, "fork"):
            sys.stderr.flush()
            r, w = os.pipe()
            pid = os.fork()
            if pid == 0:
                os.close(r)
                why = check_once(code, f, namespace)
                sys.stdout.flush()
                sys.stderr.flush()
                os.write(w, json.dumps(why).encode("utf-8"))
                os._exit(0)
            os.close(w)
            data = b""
            while chunk := os.read(r, 65536):
                data += chunk
            os.close(r)
            os.waitpid(pid, 0)
            why = json.loads(data) if data else "the check ended its process"
        else:
            why = check_once(code, f, namespace)
        ids.append(f[:-3])
        oks.append(why is None)
        whys.append(why)
    return {"id": ids, "ok": oks, "why": whys}


def main() -> int:
    script, result = sys.argv[1], sys.argv[2]
    checks_dir = os.environ.pop("VERIFY_CHECKS", "")
    want_paths = bool(os.environ.pop("VERIFY_PATHS", ""))
    keep = [n for n in os.environ.pop("VERIFY_KEEP", "").split(",") if n]
    queries = os.environ.pop("VERIFY_QUERIES", "")
    inline = bool(os.environ.pop("VERIFY_INLINE", ""))
    # The copy corral run checked: the script may have been edited since.
    copy = os.environ.pop("VERIFY_SOURCE", "")
    # So corral verify can stop this Python at its time limit, whatever started it.
    with open(os.path.join(os.path.dirname(result), "pid"), "w") as f:
        f.write(str(os.getpid()))
    status: dict = {"status": "ok", "version": platform.python_version()}

    with open(copy or script, "rb") as f:
        source = f.read()
    text = source.decode("utf-8", errors="replace")
    tree = ast.parse(source, filename=script)
    if "assert" in text:
        tree = ast.fix_missing_locations(corral_py._Checks().visit(tree))
    code = compile(tree, script, "exec")

    import random
    # A seed set, and a draw before it: random.seed() and, when numpy is already
    # there, numpy's, seen as they run; any other seed the code sets (torch.manual_seed,
    # numpy imported later, a seeded generator), read in it as corral_py reads a request.
    seeded = [False, False]

    def marks(seed):
        def marked(*a, **k):
            if not seeded[0] and corral_py.rng_drew(before, corral_py.rng_state()):
                seeded[1] = True
            seeded[0] = True
            return seed(*a, **k)
        return marked

    random.seed = marks(random.seed)
    np = sys.modules.get("numpy")
    if np is not None:
        np.random.seed = marks(np.random.seed)
    before = corral_py.rng_state()

    warned: list = []
    show = warnings.showwarning

    def record(message, category, filename, lineno, file=None, line=None):
        if len(warned) < 20:
            warned.append(f"{category.__name__}: {message}")
        show(message, category, filename, lineno, file, line)

    warnings.showwarning = record
    main_module = types.ModuleType("__main__")
    main_module.__file__ = script
    main_module.__builtins__ = __builtins__
    sys.modules["__main__"] = main_module
    sys.argv = ["-c" if inline else script, *sys.argv[3:]]
    sys.path[0] = os.getcwd() if inline else os.path.dirname(os.path.abspath(script))
    corral_py._checking = corral_py._Checked()
    if corral_queries is not None:
        corral_queries.watch(queries)
    exit_code = 0
    try:
        exec(code, main_module.__dict__)
    except SystemExit as e:
        if e.code not in (None, 0):
            status["status"] = "error"
            status["error"] = f"SystemExit: {e.code}"
            exit_code = e.code if isinstance(e.code, int) else 1
    except BaseException as e:
        status["status"] = "error"
        status["error"] = f"{type(e).__name__}: {e}"
        # As python prints it, from the script's own frames on.
        tb = e.__traceback__.tb_next if e.__traceback__ is not None else None
        if corral_queries is not None:
            corral_queries.out_of(e)
        traceback.print_exception(type(e), e, tb)
        exit_code = 1
    finally:
        warnings.showwarning = show
        if corral_queries is not None:
            corral_queries.end()
        checks = corral_py._checking.status() if corral_py._checking is not None else None
        corral_py._checking = None
        if checks:
            status["checks"] = checks
        if warned:
            status["warnings"] = warned
        if not seeded[0] and corral_py.sets_seed(text):
            seeded[0] = True
        if corral_py.rng_drew(before, corral_py.rng_state()):
            status["random"] = "seeded" if seeded[0] and not seeded[1] else "unseeded"
        status["loaded"] = loaded()
        try:
            status["objects"] = shapes(main_module.__dict__)
        except Exception:
            pass
        if want_paths:
            try:
                status["paths"] = paths(main_module.__dict__)
            except Exception:
                pass
        if keep:
            status["kept"] = save_kept(keep, os.path.join(os.path.dirname(result), "kept"), main_module.__dict__)
        # A reviewer's checks are recorded apart from the script's own.
        if status["status"] == "ok" and checks_dir and os.path.isdir(checks_dir):
            status["review_checks"] = run_checks(checks_dir, main_module.__dict__)
        tmp = result + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(status, f)
        os.replace(tmp, result)
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
