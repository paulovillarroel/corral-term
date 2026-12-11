# The blocks of a Python case, run one after another as an agent would run them with
# corral eval, written as the audit log keeps them: for bench/review/turn.R.
#
#   python turn_blocks.py SCRIPT OUT.jsonl
#
# Each top-level statement is a block, with the comment lines just above it and the imports
# before it, as an agent puts them with the code that needs them; the question
# the script's first comment lines state isn't (the user asked it), nor what writes the
# results' files (a chat answer shows them). It records what Corral's Python console
# records of a block: each table that appeared, went away or changed, with its shape
# (pandas DataFrames and 2-D numpy arrays, as frame_shapes in py/corral_py.py), the
# warnings, and whether it ended in an error.
import ast
import contextlib
import io
import json
import re
import sys
import time
import warnings

script, out = sys.argv[1], sys.argv[2]
lines = open(script, encoding="utf-8").read().splitlines()
tree = ast.parse("\n".join(lines))
writes = re.compile(r"\.to_csv\(|\.mkdir\(|\.to_parquet\(|\.savefig\(")


def is_table(x):
    shape = getattr(x, "shape", None)
    return type(x).__name__ == "DataFrame" or (type(x).__name__ == "ndarray" and shape is not None and len(shape) == 2)


def shapes(ns):
    return {k: ([int(n) for n in v.shape][:2], id(v)) for k, v in ns.items() if not k.startswith("_") and is_table(v)}


ns = {"__name__": "__main__"}
entries = []
previous_end = 0
imports = []
for i, stmt in enumerate(tree.body):
    start = stmt.lineno - 1
    # The comments just above it, not the question at the top.
    while i > 0 and start > previous_end and lines[start - 1].lstrip().startswith("#"):
        start -= 1
    code = "\n".join(lines[start:stmt.end_lineno]).strip("\n")
    previous_end = stmt.end_lineno
    if writes.search(code):
        continue
    if isinstance(stmt, (ast.Import, ast.ImportFrom)):
        imports.append(code)
        continue
    code = "\n".join(imports + [code])
    imports = []
    before = shapes(ns)
    status = "ok"
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                exec(compile(code, "<block>", "exec"), ns)
        except Exception:
            status = "error"
    after = shapes(ns)
    changes = []
    for name in sorted(set(before) | set(after)):
        b, a = before.get(name), after.get(name)
        if b != a:
            changes.append({"name": name, "before": b[0] if b else None, "after": a[0] if a else None})
    entry = {"time": time.strftime("%Y-%m-%d %H:%M:%S"), "decision": "ran", "lang": "python", "agent_pane": "bench",
             "code": code + "\n", "status": status}
    if changes:
        entry["changes"] = changes
    if caught:
        entry["warnings"] = [str(w.message) for w in caught][:20]
    entries.append(entry)

with open(out, "w", encoding="utf-8") as f:
    for e in entries:
        f.write(json.dumps(e) + "\n")
