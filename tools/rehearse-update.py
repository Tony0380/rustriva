"""Rehearse two synthetic package transitions offline. Never installs or runs a package."""

import argparse
from contextlib import closing, contextmanager, nullcontext
import hashlib
import json
import multiprocessing
from pathlib import Path
import platform
import shutil
import signal
import sqlite3
import sys
import tempfile
from time import perf_counter_ns as now


WINDOWS = "windows-x64"
MAC = "macos-arm64"
TARGETS = {("win32", "amd64"): WINDOWS, ("win32", "x86_64"): WINDOWS,
           ("darwin", "arm64"): MAC}
# generation -> readable profile formats, write format, minimum safe generation
POLICY = {1: ((1,), 1, 1), 2: ((1,), 1, 1), 3: ((1, 2), 2, 2)}
SIZE = 64 * 1024


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode("ascii")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def manifest(target, generation):
    readable, write, floor = POLICY[generation]
    return dict(publisher="rustriva-fixture", channel="offline-test", platform=target,
                generation=generation, engine=generation, helper=generation, license="MIT",
                reads=readable, writes=write, floor=floor)


def package(target, generation, **changes):
    header = encode(manifest(target, generation) | changes) + b"\n"
    return header.ljust(SIZE, bytes([generation]))


# Separate from the generator and incoming bytes. Changing fixture code cannot
# silently approve a new payload. These are test pins, never publisher keys.
PINS = {
    WINDOWS: {
        1: "96af78e3ad04a1f5135f0778d6913ba9cee41516652b283ef1c7ef19fb1cc1f8",
        2: "8a76a8a7e6ba7f084b6aa5d98f2b04654509ee4b192f13940aec0d1516ff11a3",
        3: "38671b814f221fe433565c466cb7022e077b77efc55b29a8616c321a45138122",
    },
    MAC: {
        1: "274ede33b5c2257c192b33c1770dec4b2baa67a34190eba36c3945b539600ee0",
        2: "cb45b040a22398fa4fbc4118cc47dd4be5b9eddf3ac2604f4177982524133d35",
        3: "eb0cb0ec4a78415edb57d1a4c3760ee9818fff86ad9130758f517cae268ddea5",
    },
}


class Rejected(Exception):
    """Fixed control identifier, never package content."""


def require(condition):
    if not condition:
        raise RuntimeError("Unexpected rehearsal outcome")


def verify(data, target, generation):
    if (target not in PINS or type(generation) is not int or generation not in PINS[target]
            or not data.startswith(encode(manifest(target, generation)) + b"\n")):
        raise Rejected("provenance")
    if len(data) != SIZE or digest(data) != PINS[target][generation]:
        raise Rejected("checksum")


def compatible(generation, schema, floor):
    if generation < floor:
        raise Rejected("security_floor")
    if schema not in POLICY[generation][0]:
        raise Rejected("profile_schema")


# Distinct selections and import receipts. Keep a closed workspace and a deletion
# tombstone through migration. Only the first profile gets a post-update edit.
SEED = (
    {"selected": 11, "tabs": [11, 12], "closed": [13], "deleted": [14], "imports": [15]},
    {"selected": 22, "tabs": [21, 22], "closed": [23], "deleted": [24], "imports": [25]},
)


def profile_bytes(graph, schema):
    return encode(graph if schema == 1 else {"workspace": graph})


def inventory(db, schema):
    rows = db.execute("SELECT id, graph FROM profiles ORDER BY id").fetchall()
    require([key for key, _ in rows] == [1, 2])
    graphs = []
    for _, blob in rows:
        value = json.loads(blob)
        graph = value if schema == 1 else value["workspace"]
        require(profile_bytes(graph, schema) == blob and graph.keys() == SEED[0].keys())
        require(graph["selected"] in graph["tabs"] and not set(graph["deleted"]) & set(graph["tabs"]))
        graphs.append(graph)
    return tuple(graphs)


@contextmanager
def transaction(path):
    with closing(sqlite3.connect(path, timeout=2)) as db:
        db.execute("PRAGMA synchronous=FULL")
        db.execute("PRAGMA cache_size=2")  # Exercise the on-disk rollback journal.
        db.execute("BEGIN IMMEDIATE")
        yield db
        db.commit()


def seed(path, target):
    initial = package(target, 1)
    verify(initial, target, 1)
    with transaction(path) as db:
        db.execute("CREATE TABLE state(active INTEGER, schema INTEGER, floor INTEGER)")
        db.execute("INSERT INTO state VALUES(1,1,1)")
        db.execute("CREATE TABLE packages(generation INTEGER PRIMARY KEY, artifact BLOB)")
        db.execute("INSERT INTO packages VALUES(1,?)", (initial,))
        db.execute("CREATE TABLE profiles(id INTEGER PRIMARY KEY, graph BLOB)")
        db.executemany("INSERT INTO profiles VALUES(?,?)",
                       [(i, profile_bytes(graph, 1)) for i, graph in enumerate(SEED, 1)])


def inspect(db, target):
    (state,) = db.execute("SELECT active, schema, floor FROM state")
    active, schema, floor = state
    versions = []
    for generation, data in db.execute("SELECT * FROM packages ORDER BY generation"):
        verify(data, target, generation)
        versions.append(generation)
    require(active in versions and versions == list(range(1, max(versions) + 1)))
    require((schema, floor) == POLICY[max(versions)][1:])
    compatible(active, schema, floor)
    return active, schema, floor, max(versions)


def reopen(path, target, expected, graphs):
    with transaction(path) as db:
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)])
        require(inspect(db, target) == expected)
        actual = inventory(db, expected[1])
        require(encode(actual) == encode(graphs))
        return digest(encode(actual))


def activate(path, staged, target, generation, checkpoint=lambda _: None, *, limit_space=False):
    with transaction(path) as db:
        _, schema, floor, highest = inspect(db, target)
        if generation != highest + 1:
            raise Rejected("sequence")
        # Use the exact bytes verified here. Never reopen a validated path to
        # publish it. The pointer, immutable package and profiles commit together.
        with staged.open("rb") as stream:
            data = stream.read(SIZE + 1)
        verify(data, target, generation)
        compatible(generation, schema, floor)
        _, new_schema, new_floor = POLICY[generation]
        require(new_floor >= floor)
        graphs = inventory(db, schema)
        if limit_space:
            pages, = db.execute("PRAGMA page_count").fetchone()
            db.execute(f"PRAGMA max_page_count={pages}")
        try:
            db.execute("INSERT INTO packages VALUES(?,?)", (generation, data))
        except sqlite3.OperationalError as error:
            if limit_space and error.sqlite_errorcode == sqlite3.SQLITE_FULL:
                raise Rejected("database_full") from None
            raise
        if new_schema != schema:
            require((schema, new_schema) == (1, 2))
            for key, graph in enumerate(graphs, 1):
                db.execute("UPDATE profiles SET graph=? WHERE id=?",
                           (profile_bytes(graph, new_schema), key))
        db.execute("UPDATE state SET active=?, schema=?, floor=?",
                   (generation, new_schema, new_floor))
        require(inspect(db, target) == (generation, new_schema, new_floor, generation))
        require(encode(inventory(db, new_schema)) == encode(graphs))
        checkpoint("before_commit")
    checkpoint("after_commit")


def rollback(path, target, generation):
    with transaction(path) as db:
        active, schema, floor, _ = inspect(db, target)
        require(1 <= generation < active)
        compatible(generation, schema, floor)
        inventory(db, schema)
        db.execute("UPDATE state SET active=?", (generation,))


def interrupted(path, staged, target, generation, cut, channel):
    def checkpoint(stage):
        if stage == cut:
            channel.send(stage)
            # Parent acknowledges the boundary by killing this exact process.
            # A lost parent or timeout aborts a pending transaction.
            channel.poll(30)
            raise RuntimeError

    with channel:
        try:
            activate(path, staged, target, generation, checkpoint)
        except Exception:
            return  # The parent requires the marker and a killed exit.


def kill_at(path, staged, target, generation, cut):
    ctx = multiprocessing.get_context("spawn")
    parent, child = ctx.Pipe()
    worker = ctx.Process(target=interrupted, args=(path, staged, target, generation, cut, child))
    with parent, child:
        worker.start()
        child.close()
        try:
            require(parent.poll(15) and parent.recv() == cut and worker.is_alive())
            start = now()
            worker.kill()
            worker.join(10)
            require(worker.exitcode not in (0, None))
            if sys.platform != "win32":
                require(worker.exitcode == -signal.SIGKILL)
            return start
        finally:
            if worker.is_alive():
                worker.kill()
                worker.join(5)
            worker.close()


def expect_rejection(reason, operation, *args, **kwargs):
    try:
        operation(*args, **kwargs)
    except Rejected as error:
        require(error.args == (reason,))
        return
    raise RuntimeError("Missing rejection")


def activation_fault(stage):
    require(stage == "before_commit")
    raise Rejected("activation_fault")


def lost_acknowledgement(stage):
    if stage == "after_commit":
        raise Rejected("lost_acknowledgement")


def upgrades(root, target, report):
    path, staged = root / "slots.db", root / "candidate.bin"
    seed(path, target)
    graphs = SEED
    state = (1, 1, 1, 1)
    report["initial_package_sha256"] = PINS[target][1]
    report["initial_graph_sha256"] = reopen(path, target, state, graphs)
    other = MAC if target == WINDOWS else WINDOWS
    for generation in (2, 3):
        current = generation - 1
        new_state = (generation, *POLICY[generation][1:], generation)
        row = {"from": current, "to": generation, "rejected": [], "interruptions": []}
        report["upgrades"].append(row)
        report["stage"] = "validate_fixtures"
        candidate = package(target, generation)
        verify(candidate, target, generation)
        foreign = package(other, generation)
        verify(foreign, other, generation)
        for case, reason, content, requested in (
            ("truncated", "checksum", candidate[:SIZE // 2], generation),
            ("corrupt", "checksum", candidate[:-1] + b"\0", generation),
            ("other_target", "provenance", foreign, generation),
            ("other_publisher", "provenance", package(target, generation, publisher="other"), generation),
            ("stale", "sequence", package(target, current), current),
            ("database_full", "database_full", candidate, generation),
            ("activation_fault", "activation_fault", candidate, generation),
        ):
            report["stage"] = case
            staged.write_bytes(content)
            expect_rejection(reason, activate, path, staged, target, requested, activation_fault,
                             limit_space=case == "database_full")
            reopen(path, target, state, graphs)
            row["rejected"].append(case)

        report["stage"] = "lost_acknowledgement"
        branch = root / f"{generation}-lost-ack.db"
        shutil.copyfile(path, branch)
        staged.write_bytes(candidate)
        expect_rejection("lost_acknowledgement", activate, branch, staged,
                         target, generation, lost_acknowledgement)
        receipt = reopen(branch, target, new_state, graphs)
        expect_rejection("sequence", activate, branch, staged, target, generation)
        require(reopen(branch, target, new_state, graphs) == receipt)
        row["lost_acknowledgement"] = {"recovered": generation, "replay_rejected": True,
                                       "graph_sha256": receipt}

        for cut in ("before_commit", "after_commit"):
            report["stage"] = cut
            # Fork only a closed synthetic database. Keep the two uninterrupted
            # upgrades on one continuous chain and the two cuts independent.
            branch = root / f"{generation}-{cut}.db"
            shutil.copyfile(path, branch)
            staged.write_bytes(candidate)
            start = kill_at(branch, staged, target, generation, cut)
            expected = state if cut == "before_commit" else new_state
            graph = reopen(branch, target, expected, graphs)
            row["interruptions"].append({"cut": cut, "recovered": expected[0],
                                         "kill_to_verified_ns": now() - start,
                                         "graph_sha256": graph})

        report["stage"] = "upgrade"
        start = now()
        staged.write_bytes(package(target, generation))
        activate(path, staged, target, generation)
        state = new_state
        graph = reopen(path, target, state, graphs)
        row.update(stage_to_verified_ns=now() - start, graph_sha256=graph,
                   package_sha256=digest(candidate), schema=state[1], security_floor=state[2])

        report["stage"] = "rollback"
        if generation == 2:
            with transaction(path) as db:
                blob, = db.execute("SELECT graph FROM profiles WHERE id=1").fetchone()
                saved = json.loads(blob)
                saved["tabs"].append(16)
                db.execute("UPDATE profiles SET graph=? WHERE id=1", (encode(saved),))
            graphs = (SEED[0] | {"tabs": [11, 12, 16]}, SEED[1])
            row["edited_graph_sha256"] = reopen(path, target, state, graphs)
            branch = root / "rollback.db"
            shutil.copyfile(path, branch)
            start = now()
            rollback(branch, target, 1)
            previous = (1, 1, 1, 2)
            restored = reopen(branch, target, previous, graphs)
            row["rollback"] = {"active": 1, "verified_ns": now() - start, "graph_sha256": restored}
            require(restored == row["edited_graph_sha256"])
            expect_rejection("sequence", activate, branch, staged, target, 2)
            reopen(branch, target, previous, graphs)
            row["rejected"].append("replay_after_rollback")
        else:
            for older, reason in ((1, "security_floor"), (2, "profile_schema")):
                expect_rejection(reason, rollback, path, target, older)
                reopen(path, target, state, graphs)
                row["rejected"].append(reason)
            row["rollback"] = {"active": 3, "action": "hold_for_forward_fix"}


def rehearse(target):
    report = {"format": "update-rehearsal-v1", "platform": target, "synthetic_only": True,
              "release_ready": False, "complete": False, "package_bytes": SIZE,
              "clock": "perf_counter_ns", "upgrades": [], "stage": "setup"}
    start = now()
    try:
        report["harness_sha256"] = digest(Path(__file__).read_bytes())
        with tempfile.TemporaryDirectory(prefix="rustriva-update-") as work:
            upgrades(Path(work), target, report)
            report["stage"] = "cleanup"
        report["stage"] = "verify_harness"
        require(report["harness_sha256"] == digest(Path(__file__).read_bytes()))
        report["stage"] = "verified"
        report["complete"] = True
    except (OSError, EOFError, sqlite3.Error):
        report["error"] = "storage_or_worker"
    except (RuntimeError, ValueError, LookupError, TypeError, AttributeError, Rejected):
        report["error"] = "invalid_observation"
    report["elapsed_ns"] = now() - start
    return report


class Parser(argparse.ArgumentParser):
    def error(self, message):
        super().error("Invalid arguments. See --help.")


def main(args):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--output", type=Path, help="New report file, otherwise stdout")
    output = parser.parse_args(args).output
    target = TARGETS.get((sys.platform, platform.machine().lower()))
    if target is None or sys.version_info < (3, 11):
        print("Requires Windows x64 or macOS arm64 and Python 3.11+.", file=sys.stderr)
        return 2
    try:
        with (output.open("x", encoding="utf-8") if output else nullcontext(sys.stdout)) as stream:
            report = rehearse(target)
            print(json.dumps(report, indent=2), file=stream)
        return 0 if report["complete"] else 1
    except (OSError, ValueError):
        print("Cannot write a new update report.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
