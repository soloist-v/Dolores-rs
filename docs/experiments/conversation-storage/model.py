#!/usr/bin/env python3
"""Bounded state exploration of the storage protocol, with faulty variants.
This is an executable model of stated assumptions, not a proof of SQLite or Rust.
"""
from collections import deque
from dataclasses import dataclass, replace
import json
from pathlib import Path


@dataclass(frozen=True)
class State:
    epoch: int = 0
    log: tuple = ()                 # (message identity, owning epoch, body)
    inputs: tuple = ()              # (identity, accepted epoch, applied)
    context: tuple = ()             # adopted identities, never duplicate bodies
    owner: bool = True
    work_epoch: int = -1
    phase: str = "none"
    effects: int = 0
    directory: str = "A"
    binding: str = ""
    display: str = ""
    blob: bool = True
    acknowledged: bool = False
    partial: bool = False


def transitions(s, fault):
    def emit(label, **changes):
        return label, replace(s, **changes)
    ids = [row[0] for row in s.log]
    if s.owner:
        if "u" not in ids:
            yield emit("accept/commit input", log=s.log + (("u", s.epoch, "question"),),
                       inputs=(("u", s.epoch, False),), acknowledged=True)
            if fault == "publish_before_commit":
                yield emit("publish success before COMMIT", acknowledged=True)
        else:
            yield emit("retry same command / resolve lost reply", acknowledged=True)
            if not any(row[2] for row in s.inputs):
                yield emit("adopt accepted reference", inputs=tuple((i, e, True) for i, e, _ in s.inputs),
                           context=s.context + ("u",))
        if not s.epoch:
            log = s.log + (("summary", 1, "summary"),)
            if fault == "reparent_pending":
                log = tuple((i, 1 if i == "u" else e, body) for i, e, body in log)
            yield emit("open new epoch / retain original log", epoch=1, log=log, context=("summary",))
        if s.context and s.phase == "none":
            yield emit("freeze request / admit work", work_epoch=s.epoch, phase="planned",
                       binding=s.directory, display=s.directory)
        if s.phase == "planned" and (not s.partial or fault == "dispatch_partial"):
            yield emit("dispatch exactly once", phase="dispatched", effects=s.effects + 1)
        if s.phase == "dispatched":
            yield emit("settle in original epoch", phase="settled",
                       log=s.log + (("result", s.work_epoch, "actual result"),))
        if s.phase == "unknown" and fault == "replay_after_crash":
            yield emit("replay unconfirmed external work", phase="dispatched", effects=s.effects + 1)
        if s.log and fault == "overwrite_message":
            yield emit("overwrite a committed body", log=((s.log[0][0], s.log[0][1], "changed"),) + s.log[1:])
        if s.phase == "planned" and not s.partial:
            yield emit("observe rejected/partial turn", partial=True)
        if s.directory == "A":
            changes = {"directory": "B"}
            if fault == "mutable_icon" and s.binding:
                changes["display"] = "B"
            yield emit("update current catalog", **changes)
        if fault == "gc_live" and s.binding and s.blob:
            yield emit("collect referenced icon blob", blob=False)
        yield emit("crash / revoke writer", owner=False,
                   phase="unknown" if s.phase == "dispatched" else s.phase)
    else:
        yield emit("recover without external replay", owner=True)


def check(previous, current, label):
    assert current.log[:len(previous.log)] == previous.log, "D02/D08: committed prefix changed"
    assert len({row[0] for row in current.log}) == len(current.log), "D04: duplicate message identity"
    by_id = {row[0]: row for row in current.log}
    for identity, accepted_epoch, applied in current.inputs:
        assert by_id[identity][1] == accepted_epoch, "D05/D07: input reparented during handoff"
        if identity in current.context:
            assert applied, "D07: unadopted input reached model context"
    if current.phase == "settled":
        assert by_id["result"][1] == current.work_epoch, "D05: late work assigned to current epoch"
    if current.binding:
        assert current.display == current.binding, "D10: current catalog changed historical icon"
        assert current.blob, "D15: retained snapshot lost its resource"
    assert current.effects <= 1, "D13/D17: external action replayed after crash"
    if label == "dispatch exactly once":
        assert not previous.partial, "D12: incomplete call was dispatched"
    assert not current.acknowledged or "u" in by_id, "D16: acknowledged input was not committed"


def explore(fault=None, depth=9):
    initial = State()
    queue = deque([(initial, ())])
    seen = {initial}
    edges = 0
    while queue:
        state, trace = queue.popleft()
        if len(trace) == depth:
            continue
        for label, next_state in transitions(state, fault):
            edges += 1
            try:
                check(state, next_state, label)
            except AssertionError as error:
                return {"states": len(seen), "transitions": edges, "violation": str(error),
                        "counterexample": [*trace, label]}
            if next_state not in seen:
                seen.add(next_state)
                queue.append((next_state, (*trace, label)))
    return {"states": len(seen), "transitions": edges, "depth": depth, "violation": None}


def main():
    results = {"correct": explore()}
    assert results["correct"]["violation"] is None, results["correct"]
    for fault in ("overwrite_message", "reparent_pending", "mutable_icon", "publish_before_commit",
                  "replay_after_crash", "gc_live", "dispatch_partial"):
        results[fault] = explore(fault)
        assert results[fault]["violation"], f"negative control undetected: {fault}"
    path = Path(__file__).with_name("results.json")
    path.write_text(json.dumps(results, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(results, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
