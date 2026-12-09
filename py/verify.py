"""How `corral verify` runs a Python script (rs/src/verify.rs).

    python verify.py <script> <result.json>

It runs the script as `python script.py` would, in a fresh Python that Corral started in
a copy of the project: as __main__, with its folder first on sys.path and sys.argv as
python sets it. Meanwhile it records what corral eval records about an agent's request
(corral_py, whose code it uses):
  - each assert the script runs and whether it held, the script's code rewritten as
    corral_py rewrites a request's;
  - its warnings;
  - whether it drew random numbers, and whether a seed was set (before the first draw,
    for Python's random module, which is there before the script);
  - the packages imported, with their versions, and Python's.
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

sys.path.remove(here)


def loaded() -> dict:
    """The packages imported, with their versions, and Python's first."""
    std = getattr(sys, "stdlib_module_names", set())
    names, versions = ["Python"], [platform.python_version()]
    for n in sorted({m.split(".")[0] for m in list(sys.modules)} - std - corral_py.NOT_LISTED - {"corral_py"}):
        v = getattr(sys.modules.get(n), "__version__", None)
        if not n.startswith("_") and isinstance(v, str) and v:
            names.append(n)
            versions.append(v)
    return {"name": names, "version": versions}


def main() -> int:
    script, result = sys.argv[1], sys.argv[2]
    # So corral verify can stop this Python at its time limit, whatever started it.
    with open(os.path.join(os.path.dirname(result), "pid"), "w") as f:
        f.write(str(os.getpid()))
    status: dict = {"status": "ok", "version": platform.python_version()}

    with open(script, "rb") as f:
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
    sys.argv = [script]
    sys.path[0] = os.path.dirname(os.path.abspath(script))
    corral_py._checking = corral_py._Checked()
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
        traceback.print_exception(type(e), e, tb)
        exit_code = 1
    finally:
        warnings.showwarning = show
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
        tmp = result + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(status, f)
        os.replace(tmp, result)
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
