"""What a script asks databases, for rs/src/queries.rs: each query of psycopg or psycopg2
that read or wrote, as r/verify.R notes those of DBI, in a folder with one file for each
process (a fork inherits this). pandas and SQLAlchemy ask through these two.

    watch(folder)

The driver's cursors are changed as it is imported, before the script has them, and a
script that imports neither pays nothing. One that failed gave the script nothing and isn't
noted. The connection's password isn't looked at, nor are a query's parameters, and nothing
is asked of the server. The query goes as it was sent, in a folder only the user reads:
Corral takes its values out and deletes it. An error in here is never the script's.

DuckDB isn't watched: duckdb.sql() finds the script's data frames by the frame that calls
it, and one of Corral's in between would hide them.
"""

import contextlib
import functools
import importlib.abc
import importlib.util
import json
import os
import sys
import time
import weakref

MOST = 10_000  # noted one by one; past them, only counted
LONGEST = 1_000_000  # of a query, in characters

_folder = ""
_asked = 0
_sources: dict = {}  # each database seen, with its name in the notes
# Each cursor with the query it is reading. A cursor the script lets go of goes from here,
# and what it had read is said then (_Rows.__del__).
_reading: "weakref.WeakKeyDictionary" = weakref.WeakKeyDictionary()


def _say(**line) -> None:
    with open(os.path.join(_folder, f"{os.getpid()}.jsonl"), "ab") as f:
        f.write(json.dumps(line).encode("utf-8") + b"\n")


class _Rows:
    """The rows a query has given: said at its result's end, each second until then, and
    when the script leaves it."""

    def __init__(self, n: int, ended: bool):
        self.n, self.rows, self.ended, self.at, self.said = n, 0, ended, time.time(), 0 if ended else None

    def add(self, more: int, ended: bool) -> None:
        self.rows += more
        self.ended = ended
        if ended or time.time() - self.at >= 1:
            self.say()

    def say(self) -> None:
        if self.said != self.rows or self.ended:
            self.at, self.said = time.time(), self.rows
            _say(n=self.n, rows=self.rows, all=self.ended)

    def __del__(self):
        with contextlib.suppress(Exception):
            if not self.ended:
                self.say()


def _source(cursor) -> str:
    """The name of a cursor's database, said the first time: with the process that saw it,
    since a fork goes on with the ones its parent had, and with others of its own."""
    about = cursor.connection.info
    source = (getattr(cursor, "corral_driver", "psycopg"), about.host, about.port, about.dbname)
    if source not in _sources:
        _sources[source] = f"{os.getpid()}.{len(_sources) + 1}"
        _say(source=_sources[source], driver=source[0], host=source[1], port=str(source[2]), database=source[3])
    return _sources[source]


def _text(query, cursor) -> str:
    if isinstance(query, (bytes, bytearray)):
        return bytes(query).decode("utf-8", errors="replace")
    return query if isinstance(query, str) else query.as_string(cursor)


def _note(cursor, query, at: float, table: str = "", reads: bool = True, gives=None) -> None:
    """A query that ended well. The rows it gives come later, as the script fetches them;
    `gives`: whether it gives any, where its cursor doesn't say."""
    global _asked
    with contextlib.suppress(Exception):
        _end(cursor)
        _asked += 1
        if _asked > MOST:
            if _asked % 1000 == 1:
                _say(over=_asked - MOST)
            return
        line = {"n": _asked, "from": _source(cursor), "at": round(at, 3)}
        if table:
            line.update(table=table, reads=reads)
        else:
            text = _text(query, cursor)
            if len(text) <= LONGEST:
                line["sql"] = text
        # One with a name is the server's, and says what it gives with its first rows.
        if gives is None:
            gives = cursor.description is not None or bool(getattr(cursor, "name", None))
        if gives:
            none = cursor.rowcount == 0
            if none:
                line["rows"] = 0
            reading = _Rows(_asked, none)
        elif cursor.rowcount >= 0:
            line["changed"] = cursor.rowcount
        _say(**line)
        if gives:
            _reading[cursor] = reading


def _rows(cursor, more: int, ended: bool) -> None:
    """Rows the script fetched."""
    with contextlib.suppress(Exception):
        r = _reading.get(cursor)
        if r is not None and not r.ended:
            # One with a name counts the rows of its last fetch.
            r.add(more, ended or (r.rows + more == cursor.rowcount and not getattr(cursor, "name", None)))


def _end(cursor) -> None:
    """The script goes on to something else: what it had read is said."""
    _reading.pop(cursor, None)


def end() -> None:
    """The script ended."""
    with contextlib.suppress(Exception):
        for cursor in list(_reading):
            _end(cursor)
        if _asked > MOST:
            _say(over=_asked - MOST)


def out_of(error) -> None:
    """An error's traceback as the script alone would have it, without the lines of this."""
    seen: list = []
    while error is not None and error not in seen:
        seen.append(error)
        at = error.__traceback__
        while at is not None and at.tb_next is not None:
            if at.tb_next.tb_frame.f_code.co_filename == __file__:
                at.tb_next = at.tb_next.tb_next
            else:
                at = at.tb_next
        error = error.__cause__ or error.__context__


def _asks(run):
    """A cursor's method that sends a query: its first argument."""

    @functools.wraps(run)
    def asking(self, *a, **k):
        at = time.time()
        out = run(self, *a, **k)
        _note(self, a[0] if a else next(iter(k.values()), ""), at)
        return out

    return asking


def _gives(fetch, count, ended):
    """A cursor's method that gives rows: how many, and whether they were the last."""

    @functools.wraps(fetch)
    def giving(self, *a, **k):
        out = fetch(self, *a, **k)
        _rows(self, count(out), ended(out))
        return out

    return giving


def _steps(step):
    """A cursor's __next__."""

    @functools.wraps(step)
    def stepping(self):
        try:
            out = step(self)
        except StopIteration:
            _rows(self, 0, True)
            raise
        _rows(self, 1, False)
        return out

    return stepping


def _each(rows):
    """A cursor's method that gives rows one by one, as a generator."""

    @functools.wraps(rows)
    def giving(self, *a, **k):
        for row in rows(self, *a, **k):
            _rows(self, 1, False)
            yield row
        _rows(self, 0, True)

    return giving


_FETCHES = {
    "fetchone": (lambda out: out is not None, lambda out: out is None),
    "fetchmany": (len, lambda out: not out),
    "fetchall": (len, lambda out: True),
}


def _psycopg(m) -> None:
    for cls in (m.Cursor, m.ServerCursor):
        own = vars(cls)
        for name in ("execute", "executemany"):
            if name in own:
                setattr(cls, name, _asks(own[name]))
        for name, (count, ended) in _FETCHES.items():
            if name in own:
                setattr(cls, name, _gives(own[name], count, ended))
        # A generator of its own, or the cursor itself, with a __next__.
        if "__next__" in own:
            cls.__next__ = _steps(own["__next__"])
        elif "__iter__" in own:
            cls.__iter__ = _each(own["__iter__"])
    stream = m.Cursor.stream

    @functools.wraps(stream)
    def streaming(self, query, *a, **k):
        at, n = time.time(), 0
        for row in stream(self, query, *a, **k):
            if n == 0:
                _note(self, query, at, gives=True)
            n += 1
            _rows(self, 1, False)
            yield row
        if n == 0:
            _note(self, query, at, gives=True)
        _rows(self, 0, True)

    m.Cursor.stream = streaming
    copy = m.Cursor.copy

    @contextlib.contextmanager
    def copying(self, statement, *a, **k):
        at = time.time()
        with copy(self, statement, *a, **k) as c:
            yield c
        _note(self, statement, at, gives=False)

    m.Cursor.copy = functools.wraps(copy)(copying)


def _psycopg2(m) -> None:
    """Its cursors and connections are C's, which can't be changed: the ones the script gets
    are of a class of their own, under the class it asked for, if it asked for one."""
    base, connection, connect = m.extensions.cursor, m.extensions.connection, m.connect

    class Cursor(base):
        corral_driver = "psycopg2"
        execute, executemany = _asks(base.execute), _asks(base.executemany)
        __next__ = _steps(base.__next__)

        def copy_expert(self, sql, *a, **k):
            at = time.time()
            super().copy_expert(sql, *a, **k)
            _note(self, sql, at, gives=False)

        def copy_from(self, file, table, *a, **k):
            at = time.time()
            super().copy_from(file, table, *a, **k)
            _note(self, "", at, table, False, gives=False)

        def copy_to(self, file, table, *a, **k):
            at = time.time()
            super().copy_to(file, table, *a, **k)
            _note(self, "", at, table, gives=False)

    for name, (count, ended) in _FETCHES.items():
        setattr(Cursor, name, _gives(getattr(base, name), count, ended))

    @functools.lru_cache(maxsize=None)
    def under(given, own, c):
        if given is None or given is c:
            return own
        if not isinstance(given, type) or not issubclass(given, c) or issubclass(given, own):
            return given
        return type(given.__name__, (given, own), {"__module__": given.__module__, "__doc__": given.__doc__})

    class Connection(connection):
        def cursor(self, name=None, cursor_factory=None, *a, **k):
            return super().cursor(name, under(cursor_factory or self.cursor_factory, Cursor, base), *a, **k)

    @functools.wraps(connect)
    def connecting(dsn=None, connection_factory=None, *a, **k):
        return connect(dsn, under(connection_factory, Connection, connection), *a, **k)

    m.connect = connecting


_DRIVERS = {"psycopg": _psycopg, "psycopg2": _psycopg2}


class _Importing(importlib.abc.MetaPathFinder):
    """Changes a driver as it is imported."""

    def find_spec(self, name, path=None, target=None):
        if name not in _DRIVERS:
            return None
        sys.meta_path.remove(self)
        try:
            spec = importlib.util.find_spec(name)
        finally:
            sys.meta_path.insert(0, self)
        if spec is None or spec.loader is None:
            return spec
        load = spec.loader.exec_module

        def loading(module):
            load(module)
            try:
                _DRIVERS[name](module)
            except Exception:  # noqa: BLE001 - the script goes on, and the record says it wasn't watched
                with contextlib.suppress(Exception):
                    _say(unwatched=True)

        with contextlib.suppress(Exception):
            spec.loader.exec_module = loading
        return spec


def watch(folder: str) -> None:
    global _folder
    _folder = folder
    sys.meta_path.insert(0, _Importing())
