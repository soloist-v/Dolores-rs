"""Finite design exploration, not a proof of Rust or external driver behavior."""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass, replace
import json
from pathlib import Path
from typing import Callable, Hashable, Iterable

Transition = tuple[str, Hashable]


def explore(initial: Hashable, successors: Callable, invariant: Callable) -> dict:
    queue = deque([initial])
    paths = {initial: ()}
    transitions = 0
    while queue:
        state = queue.popleft()
        problem = invariant(state)
        if problem:
            return {
                "safe": False, "states": len(paths), "transitions": transitions,
                "violation": problem, "trace": list(paths[state]),
            }
        for action, target in successors(state):
            transitions += 1
            if target not in paths:
                paths[target] = paths[state] + (action,)
                queue.append(target)
    return {"safe": True, "states": len(paths), "transitions": transitions}


@dataclass(frozen=True)
class Run:
    # Each item is one supervised local work: Reserved/Running/Recording/Settled.
    phases: tuple[int, ...] = (0, 0)
    intent: str = ""
    admitted: int = 0
    cutoff: int = 0
    finished: bool = False


def run_edges(s: Run, *, late_admission=False, early_finish=False) -> Iterable[Transition]:
    if s.finished:
        return
    if not s.intent:
        for intent in ("Interrupted", "Completed"):
            yield f"select-{intent}", replace(s, intent=intent, cutoff=s.admitted)
    for i, phase in enumerate(s.phases):
        target = list(s.phases)
        if phase == 0 and (not s.intent or late_admission):
            target[i] = 1
            yield f"admit-work-{i}", replace(
                s, phases=tuple(target), admitted=s.admitted | (1 << i))
        if phase == 0 and s.intent:
            target[i] = 2
            yield f"record-not-dispatched-{i}", replace(s, phases=tuple(target))
        if phase == 1:
            target[i] = 2
            yield f"local-exit-{i}", replace(s, phases=tuple(target))
        if phase == 2:
            target[i] = 3
            yield f"commit-observation-{i}", replace(s, phases=tuple(target))
    if s.intent and (early_finish or all(p == 3 for p in s.phases)):
        yield "publish-finished", replace(s, finished=True)


def run_invariant(s: Run) -> str | None:
    if s.intent and s.admitted & ~s.cutoff:
        return "work admitted after EndIntent closed admission"
    if s.finished and any(p != 3 for p in s.phases):
        return "Finished with local work or required observation commits remaining"
    return None


@dataclass(frozen=True)
class Runs:
    # Stage 0: old run active; 1: old finished; 2: new run active.
    stage: int = 0
    delivered: bool = False
    cancelled: tuple[bool, bool] = (False, False)


def identity_edges(s: Runs, *, target_current=False) -> Iterable[Transition]:
    if s.stage < 2:
        yield ("finish-old-run" if s.stage == 0 else "start-new-run"), replace(
            s, stage=s.stage + 1)
    if not s.delivered:
        target = 1 if target_current and s.stage == 2 else 0
        cancelled = list(s.cancelled)
        cancelled[target] = True
        yield "deliver-stop-for-old-RunId", replace(
            s, delivered=True, cancelled=tuple(cancelled))


def identity_invariant(s: Runs) -> str | None:
    return "old RunId stop cancelled the new run" if s.cancelled[1] else None


@dataclass(frozen=True)
class Child:
    created: bool = False
    registered: bool = False
    running: bool = False
    stopped: bool = False
    cancelled: bool = False


def child_edges(s: Child, *, unowned_start=False) -> Iterable[Transition]:
    if not s.created and not s.stopped:
        # Preparation itself is already supervised; this bit represents the child.
        yield "prepare-child", replace(s, created=True)
    if s.created and not s.registered:
        yield "register-parent-obligation", replace(s, registered=True)
    if s.created and not s.running and not s.stopped and (
            s.registered or unowned_start):
        yield "admit-child", replace(s, running=True)
    if not s.stopped:
        yield "stop-parent", replace(
            s, stopped=True,
            cancelled=s.cancelled or (s.running and s.registered))


def child_invariant(s: Child) -> str | None:
    if s.running and not s.registered:
        return "child ran before parent obligation was registered"
    if s.running and s.stopped and not s.cancelled:
        return "parent stopped but its running child was not cancelled"
    return None


@dataclass(frozen=True)
class Tools:
    # Four scopes: root, two children, one grandchild. Pool objects are immutable.
    views: tuple[int | None, ...] = (3, None, None, None)
    bindings: tuple[tuple[int, int] | None, ...] = ((11, 22), None, None, None)


def tool_edges(s: Tools, *, rebuild=False) -> Iterable[Transition]:
    for parent, child in ((0, 1), (0, 2), (1, 3)):
        if s.views[parent] is not None and s.views[child] is None:
            views, bindings = list(s.views), list(s.bindings)
            views[child] = views[parent]
            bindings[child] = (100 + child, 200 + child) if rebuild else bindings[parent]
            yield f"fork-{parent}-to-{child}", Tools(tuple(views), tuple(bindings))
    for scope, view in enumerate(s.views):
        if view is not None:
            for bit in (1, 2):
                if view & bit:
                    views = list(s.views)
                    views[scope] = view & ~bit
                    yield f"hide-{bit}-in-scope-{scope}", replace(s, views=tuple(views))


def tool_invariant(s: Tools) -> str | None:
    for binding in s.bindings[1:]:
        if binding is not None and binding != s.bindings[0]:
            return "inherited ToolId resolves to a different object"
    return None


@dataclass(frozen=True)
class Steering:
    # 0=not submitted, 1=accept commit pending, 2=accepted, 3=applied, 4=not applied.
    inputs: tuple[int, int] = (0, 0)
    applications: tuple[int, int] = (0, 0)
    plan_watermark: int = 0
    reply_watermark: int = -1
    running: bool = False
    attempts: int = 0
    intent: str = ""
    finished: bool = False
    stale_admission: bool = False


def steering_pending(s: Steering) -> bool:
    return any(item in (1, 2) for item in s.inputs)


def steering_edges(s: Steering, *, stale_dispatch=False,
                   finish_with_input=False, duplicate_apply=False) -> Iterable[Transition]:
    if s.finished:
        return
    applied = sum(s.applications)
    if not s.intent:
        for i, item in enumerate(s.inputs):
            if item == 0 and all(previous >= 2 for previous in s.inputs[:i]):
                inputs = list(s.inputs)
                inputs[i] = 1
                yield f"reserve-steer-{i}", replace(s, inputs=tuple(inputs))
        yield "request-stop", replace(s, intent="Interrupted")
    for i, item in enumerate(s.inputs):
        inputs = list(s.inputs)
        if item == 1:
            inputs[i] = 2
            yield f"accept-steer-{i}", replace(s, inputs=tuple(inputs))
        if item == 2 and s.intent:
            inputs[i] = 4
            yield f"record-not-applied-{i}", replace(s, inputs=tuple(inputs))
        if ((item == 2 or (duplicate_apply and item == 3))
                and not s.running and not s.intent
                and all(previous == 3 for previous in s.inputs[:i])):
            inputs[i] = 3
            applications = list(s.applications)
            applications[i] += 1
            yield f"apply-steer-{i}", replace(
                s, inputs=tuple(inputs), applications=tuple(applications))
    if s.running:
        yield "record-model-completion", replace(
            s, running=False, reply_watermark=s.plan_watermark)
        if steering_pending(s) or s.intent:
            yield "cancel-old-attempt", replace(s, running=False, reply_watermark=-1)
    if not s.intent and not s.running:
        if not steering_pending(s) and s.plan_watermark != applied:
            yield "freeze-current-input-plan", replace(s, plan_watermark=applied)
        fresh = not steering_pending(s) and s.plan_watermark == applied
        if s.attempts < 3 and (fresh or stale_dispatch):
            yield "admit-model-attempt", replace(
                s, running=True, attempts=s.attempts + 1,
                stale_admission=s.stale_admission or not fresh)
        if s.reply_watermark == applied and s.reply_watermark >= 0:
            if not steering_pending(s) or finish_with_input:
                yield "select-completed", replace(s, intent="Completed")
    # Negative variant permits normal completion to bypass the input constraint.
    if s.intent and not s.running and (
            not steering_pending(s) or (finish_with_input and s.intent == "Completed")):
        yield "publish-run-finished", replace(s, finished=True)


def steering_invariant(s: Steering) -> str | None:
    if s.stale_admission:
        return "old plan admitted work across a pending or unapplied steer"
    if any(count > 1 for count in s.applications):
        return "one InputId was applied to context more than once"
    if s.intent == "Completed" and steering_pending(s):
        return "normal completion selected while steer still needs resolution"
    if s.finished and (s.running or steering_pending(s)):
        return "Finished before local work or accepted input was resolved"
    return None


def validate() -> dict:
    positive = {
        "run_lifecycle": explore(Run(), run_edges, run_invariant),
        "run_identity": explore(Runs(), identity_edges, identity_invariant),
        "child_ownership": explore(Child(), child_edges, child_invariant),
        "tool_inheritance": explore(Tools(), tool_edges, tool_invariant),
        "live_steering": explore(Steering(), steering_edges, steering_invariant),
    }
    negative = {
        "allow_admission_after_stop": explore(
            Run(), lambda s: run_edges(s, late_admission=True), run_invariant),
        "finish_before_quiescence": explore(
            Run(), lambda s: run_edges(s, early_finish=True), run_invariant),
        "stop_targets_current_run": explore(
            Runs(), lambda s: identity_edges(s, target_current=True), identity_invariant),
        "start_child_before_registration": explore(
            Child(), lambda s: child_edges(s, unowned_start=True), child_invariant),
        "rebuild_child_tool_objects": explore(
            Tools(), lambda s: tool_edges(s, rebuild=True), tool_invariant),
        "ignore_pending_input_at_admission": explore(
            Steering(), lambda s: steering_edges(s, stale_dispatch=True), steering_invariant),
        "complete_with_unresolved_steer": explore(
            Steering(), lambda s: steering_edges(s, finish_with_input=True), steering_invariant),
        "apply_same_input_twice": explore(
            Steering(), lambda s: steering_edges(s, duplicate_apply=True), steering_invariant),
    }
    assert all(result["safe"] for result in positive.values()), positive
    assert all(not result["safe"] for result in negative.values()), negative
    # Local hide after fork must not mutate the child's snapshot.
    root = Tools()
    child = dict(tool_edges(root))["fork-0-to-1"]
    hidden = dict(tool_edges(child))["hide-1-in-scope-0"]
    assert hidden.views[0] == 2 and hidden.views[1] == 3
    assert hidden.bindings[0] is hidden.bindings[1]
    # Receiving input can proceed even while the old model operation is running.
    busy = dict(steering_edges(Steering()))["admit-model-attempt"]
    queued = dict(steering_edges(busy))["reserve-steer-0"]
    accepted = dict(steering_edges(queued))["accept-steer-0"]
    assert accepted.running and accepted.inputs[0] == 2
    assert "select-completed" not in dict(steering_edges(accepted))
    assert accepted.intent == ""  # Steering itself never stops the whole Run.
    return {
        "method": "bounded breadth-first exploration",
        "bounds": {
            "run_work": 2, "ordered_runs": 2,
            "child_runs": 1, "tool_scopes": 4, "canonical_tools": 2,
            "steering_inputs": 2, "steering_model_attempts": 3,
        },
        "positive": positive,
        "negative": negative,
        "snapshot_and_python_object_identity_checks": "passed",
        "steer_acceptance_during_active_work_checks": "passed",
    }


if __name__ == "__main__":
    report = validate()
    path = Path(__file__).with_name("results.json")
    path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(report, indent=2, ensure_ascii=False))
