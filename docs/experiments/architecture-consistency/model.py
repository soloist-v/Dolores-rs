#!/usr/bin/env python3
"""Bounded models of the proposed commit, refresh and context-edit boundaries."""

from collections import deque
from dataclasses import asdict, dataclass, replace
import json
from pathlib import Path


def explore(initial, successors, invariant, terminal=None):
    queue = deque([initial])
    parents = {initial: None}
    edges = 0
    terminal_count = 0
    while queue:
        state = queue.popleft()
        next_states = list(successors(state))
        error = invariant(state)
        if not error and not next_states:
            terminal_count += 1
            if terminal:
                error = terminal(state)
        if error:
            trace = []
            cursor = state
            while parents[cursor] is not None:
                previous, action = parents[cursor]
                trace.append(action)
                cursor = previous
            return {
                "passed": False,
                "states": len(parents),
                "transitions": edges,
                "error": error,
                "trace": list(reversed(trace)),
                "counterexample": asdict(state),
            }
        for action, following in next_states:
            if following == state:
                continue
            edges += 1
            if following not in parents:
                parents[following] = (state, action)
                queue.append(following)
    return {
        "passed": True,
        "states": len(parents),
        "transitions": edges,
        "terminal_states": terminal_count,
    }


@dataclass(frozen=True)
class Command:
    runs: int = 0
    receipt: bool = False
    outbox: bool = False
    published: bool = False
    online: bool = True
    crashed: bool = False
    retried: bool = False
    pending_receipt: bool = False


def command_model(atomic=True):
    def submit(state, retry):
        if state.receipt:
            return replace(state, retried=retry or state.retried)
        return replace(
            state,
            runs=state.runs + 1,
            receipt=atomic,
            outbox=atomic,
            pending_receipt=not atomic,
            retried=retry or state.retried,
        )

    def successors(state):
        if not state.online:
            yield "restart", replace(state, online=True)
            return
        if state.runs == 0:
            yield "submit", submit(state, False)
        if state.runs and not state.retried and not state.pending_receipt:
            yield "retry_same_command", submit(state, True)
        if state.pending_receipt:
            yield "commit_receipt", replace(
                state, receipt=True, outbox=True, pending_receipt=False
            )
        if state.outbox and not state.published:
            yield "publish", replace(state, published=True)
        if not state.crashed:
            yield "crash", replace(
                state, online=False, crashed=True, pending_receipt=False
            )

    def invariant(state):
        if state.runs > 1:
            return "one command created two runs"
        if state.published and not (state.runs == 1 and state.receipt):
            return "published before durable acceptance"

    def terminal(state):
        if not (state.receipt and state.published):
            return "accepted command has no recoverable receipt or invalidation"

    return explore(Command(), successors, invariant, terminal)


@dataclass(frozen=True)
class Refresh:
    store: int = 0
    outbox: int = 0
    enrolled: bool = False
    ready: bool = False
    events: int = 0
    wanted: int = -1
    cached: int = -1
    query: int = -1
    queries: int = 0


def refresh_model(subscribe_first=True, preserve_dirty=True):
    def successors(state):
        if state.store < 2:
            version = state.store + 1
            yield f"commit_{version}", replace(
                state, store=version, outbox=state.outbox | (1 << version)
            )
        if not state.enrolled:
            yield "subscribe", replace(state, enrolled=True)
        if not state.ready and (state.enrolled or not subscribe_first):
            yield "ready", replace(state, ready=True, wanted=state.store)
        for version in (1, 2):
            bit = 1 << version
            if state.outbox & bit:
                yield f"broadcast_{version}", replace(
                    state,
                    outbox=state.outbox & ~bit,
                    events=state.events | bit if state.enrolled else state.events,
                )
            if state.events & bit and state.ready:
                yield f"receive_{version}", replace(
                    state, events=state.events & ~bit, wanted=max(state.wanted, version)
                )
        if (
            state.ready
            and state.query < 0
            and state.cached < state.wanted
            and state.queries < 3
        ):
            yield f"query_at_{state.store}", replace(
                state, query=state.store, queries=state.queries + 1
            )
        if state.query >= 0:
            yield f"reply_{state.query}", replace(
                state,
                cached=max(state.cached, state.query),
                wanted=max(state.wanted, state.query) if preserve_dirty else state.query,
                query=-1,
            )

    def invariant(state):
        if state.cached > state.store:
            return "query exposed an uncommitted value"

    def terminal(state):
        if state.cached != state.store:
            return "client is stale after the finite system becomes quiescent"

    return explore(Refresh(), successors, invariant, terminal)


@dataclass(frozen=True)
class Edit:
    active_run: int = 1
    head: int = 0
    proposed: bool = False
    applications: int = 0
    applied_to: int = 0
    applied_at_head: int = -1
    receipt: bool = False
    rejected: bool = False
    pending_receipt: bool = False
    online: bool = True
    crashed: bool = False


def edit_model(check_version=True, atomic=True):
    def successors(state):
        if not state.online:
            yield "restart", replace(state, online=True)
            return
        if state.active_run == 1:
            yield "replace_run_and_context", replace(state, active_run=2, head=1)
        if not state.proposed:
            yield "old_worker_proposes_edit", replace(state, proposed=True)
        if state.proposed and not (state.receipt or state.rejected or state.pending_receipt):
            if check_version and (state.active_run != 1 or state.head != 0):
                yield "reject_stale_edit", replace(state, rejected=True)
            else:
                yield "apply_edit", replace(
                    state,
                    applications=state.applications + 1,
                    applied_to=state.active_run,
                    applied_at_head=state.head,
                    # This particular edit appends a message without switching branches.
                    # Its operation id must still prevent a replay after restart.
                    receipt=atomic,
                    pending_receipt=not atomic,
                )
        if state.pending_receipt:
            yield "commit_edit_receipt", replace(
                state, pending_receipt=False, receipt=True
            )
        if not state.crashed:
            yield "crash", replace(
                state, online=False, crashed=True, pending_receipt=False
            )

    def invariant(state):
        if state.applications > 1:
            return "one context operation was applied twice"
        if state.applications and (state.applied_to != 1 or state.applied_at_head != 0):
            return "late edit changed a different run or context head"
        if state.receipt and state.applications != 1:
            return "edit receipt disagrees with the committed change"

    return explore(Edit(), successors, invariant)


def external_effect_ambiguity():
    # A remote write and its local receipt cannot share an SQLite transaction.
    worlds = [
        {"durable_phase": "dispatching", "remote_effects": 0},
        {"durable_phase": "dispatching", "remote_effects": 1},
    ]
    assert worlds[0]["durable_phase"] == worlds[1]["durable_phase"]
    actions = {
        "repeat": [world["remote_effects"] + 1 for world in worlds],
        "skip": [world["remote_effects"] for world in worlds],
    }
    assert all(any(count != 1 for count in outcomes) for outcomes in actions.values())
    return {
        "local_observations_equal": True,
        "worlds": worlds,
        "recovery_actions_remote_effect_counts": actions,
        "conclusion": "Without additional remote evidence, neither repeat nor skip guarantees exactly one effect.",
    }


def report():
    positive = {
        "atomic_command_receipt": command_model(),
        "subscribe_then_query_with_dirty_watermark": refresh_model(),
        "versioned_atomic_context_edit": edit_model(),
    }
    negative = {
        "separate_command_receipt": command_model(atomic=False),
        "query_before_subscription": refresh_model(subscribe_first=False),
        "response_clears_new_dirty_watermark": refresh_model(preserve_dirty=False),
        "context_edit_without_version_check": edit_model(check_version=False),
        "separate_context_edit_receipt": edit_model(atomic=False),
    }
    assert all(item["passed"] for item in positive.values()), positive
    assert all(not item["passed"] for item in negative.values()), negative
    return {
        "scope": "Finite Python models of design contracts, not proofs of Rust, SQLite, networks or remote services.",
        "bounds": {
            "command": "one idempotency key, one retry, at most one crash",
            "refresh": "one representative client, two commits, at most three queries; finite delivery and no reconnect",
            "edit": "one old worker, two run/context generations, one edit, at most one crash",
        },
        "positive": positive,
        "negative_controls": negative,
        "external_effect_ambiguity": external_effect_ambiguity(),
    }


if __name__ == "__main__":
    result = report()
    destination = Path(__file__).with_name("results.json")
    destination.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(result, indent=2, ensure_ascii=False))
