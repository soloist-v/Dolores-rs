#!/usr/bin/env python3
"""Bounded design model, not a production-runtime or SQLite correctness proof."""
from collections import deque
from dataclasses import dataclass, replace
from itertools import permutations
import json
from pathlib import Path

# Input: new, reserved, accepted, applied, rejected, not_applied.
NEW, RESERVED, ACCEPTED, APPLIED, REJECTED, NOT_APPLIED = range(6)
OPEN, SEALING, CLOSED = range(3)
# Child: executing, outcome/notice intent durable, notice accepted, applied, not_applied.
EXECUTING, REPORT_PREPARED, REPORT_ACCEPTED, REPORT_APPLIED, REPORT_NOT_APPLIED = range(5)
NOTICE = 2


@dataclass(frozen=True)
class State:
    scope: int = OPEN
    inputs: tuple[int, int] = (NEW, NEW)
    order: tuple[int, ...] = ()
    child: int = EXECUTING
    child_closed: bool = False
    candidate: bool = True  # Root already proposed an answer while child is busy.
    stopped: bool = False


def pending(state):
    return tuple(i for i in state.order if
                 (state.child == REPORT_ACCEPTED if i == NOTICE
                  else state.inputs[i] == ACCEPTED))


def reservations(state):
    return state.inputs.count(RESERVED)


def invariant(state):
    if state.scope == CLOSED:
        assert not reservations(state) and not pending(state)
        assert state.child_closed and state.child >= REPORT_APPLIED
    if state.scope != OPEN and not state.stopped:
        assert state.candidate
        assert not reservations(state) and not pending(state)
        assert state.child == REPORT_APPLIED
    if state.child_closed:
        assert state.scope != OPEN and state.child >= REPORT_APPLIED
    assert len(state.order) == len(set(state.order))
    for index, value in enumerate(state.inputs):
        assert (index in state.order) == (value in (ACCEPTED, APPLIED, NOT_APPLIED))
    assert (NOTICE in state.order) == (state.child >= REPORT_ACCEPTED)


def set_input(state, index, value, **changes):
    items = list(state.inputs)
    items[index] = value
    return replace(state, inputs=tuple(items), **changes)


def transitions(state, allow_stop):
    for index, value in enumerate(state.inputs):
        if value == NEW:
            yield f"reserve-{index}", set_input(
                state, index, RESERVED if state.scope == OPEN else REJECTED)
        if value == RESERVED:
            # Previously admitted intake remains supervised during forced stop.
            yield f"commit-{index}", set_input(
                state, index, ACCEPTED, order=state.order + (index,))
    if state.child == EXECUTING:
        # No gap where work disappears before its expected notice is known.
        yield "child-outcome-and-notice-intent", replace(state, child=REPORT_PREPARED)
    if state.child == REPORT_PREPARED:
        yield "accept-notice", replace(state, child=REPORT_ACCEPTED,
                                       order=state.order + (NOTICE,))
    inbox = pending(state)
    if inbox:
        first = inbox[0]  # Only a continuous acceptance-order prefix is adopted.
        if first == NOTICE:
            child = REPORT_APPLIED if state.scope == OPEN else REPORT_NOT_APPLIED
            yield "settle-notice", replace(state, child=child, candidate=False)
        else:
            value = APPLIED if state.scope == OPEN else NOT_APPLIED
            yield f"settle-input-{first}", set_input(state, first, value, candidate=False)
    if state.scope == OPEN:
        if not state.candidate and not reservations(state) and not inbox:
            yield "model-new-completion-candidate", replace(state, candidate=True)
        if (state.candidate and not reservations(state) and not inbox
                and state.child == REPORT_APPLIED):
            yield "seal-normal", replace(state, scope=SEALING)
        if allow_stop:
            yield "force-stop", replace(state, scope=SEALING, stopped=True)
    elif state.scope == SEALING:
        if state.child >= REPORT_APPLIED and not state.child_closed:
            yield "close-idle-child", replace(state, child_closed=True)
        if state.child_closed and not reservations(state) and not inbox:
            yield "finish-root", replace(state, scope=CLOSED)


def explore(allow_stop):
    initial = State()
    queue, visited = deque([initial]), {initial}
    edge_count = 0
    while queue:
        state = queue.popleft()
        invariant(state)
        edges = list(transitions(state, allow_stop))
        assert edges or state.scope == CLOSED, "a nonterminal state has no modeled progress"
        for _, next_state in edges:
            edge_count += 1
            invariant(next_state)
            if next_state not in visited:
                visited.add(next_state)
                queue.append(next_state)
    return {"states": len(visited), "transitions": edge_count,
            "closed_states": sum(s.scope == CLOSED for s in visited),
            "forced_stop_states": sum(s.stopped for s in visited)}


def idle_wakeup():
    checked = 0
    operations = ("reserve-a", "commit-a", "reserve-b", "commit-b")
    for order in permutations(operations):
        if any(order.index(f"reserve-{i}") > order.index(f"commit-{i}") for i in "ab"):
            continue
        current_run = None
        allocated = 0
        assigned = {}
        accepted = {}
        for operation in order:
            kind, sender = operation.split("-")
            if kind == "reserve":
                if current_run is None:
                    allocated += 1
                    current_run = f"followup-{allocated}"
                assigned[sender] = current_run
            else:
                accepted[sender] = assigned[sender]
        assert allocated == 1 and accepted["a"] == accepted["b"]
        checked += 1
    return {"successful_two_sender_interleavings": checked, "runs_per_interleaving": 1}


def negative_witnesses():
    # These deliberately omit one required fence; both must violate the invariant.
    witnesses = [
        State(scope=SEALING, inputs=(RESERVED, NEW), order=(NOTICE,), child=REPORT_APPLIED),
        State(scope=SEALING, child=REPORT_PREPARED),
    ]
    caught = 0
    for state in witnesses:
        invariant(replace(state, scope=OPEN))  # Candidate was coherent before unsafe sealing.
        try:
            invariant(state)
        except AssertionError:
            caught += 1
    assert caught == 2
    return ["normal seal with admitted intake", "normal seal before child notice settlement"]


def wait_protocol(wake_on_input):
    # Parent waits for a result; child needs an answer before it can finish.
    # State = parent stage, child stage, question queued, reply queued.
    initial = ("waiting", "ask", False, False)
    queue, visited, terminal, deadlocks = deque([initial]), {initial}, 0, 0
    trace = []
    while queue:
        state = queue.popleft()
        parent, child, question, reply = state
        edges = []
        if child == "ask":
            edges.append(("child sends question", (parent, "waiting", True, reply)))
        if parent == "waiting" and question and wake_on_input:
            edges.append(("parent wait returns input_available", ("adopt", child, question, reply)))
        if parent == "adopt":
            edges.append(("parent adopts question", ("answer", child, False, reply)))
        if parent == "answer":
            edges.append(("parent sends reply", ("waiting", child, question, True)))
        if child == "waiting" and reply:
            edges.append(("child adopts reply", (parent, "working", question, False)))
        if child == "working":
            edges.append(("child finishes result", (parent, "done", question, reply)))
        if parent == "waiting" and child == "done" and not question:
            edges.append(("parent observes result", ("done", child, question, reply)))
        if not edges:
            if parent == child == "done":
                terminal += 1
            else:
                deadlocks += 1
        for action, following in edges:
            if following not in visited:
                trace.append(action)
                visited.add(following)
                queue.append(following)
    if wake_on_input:
        assert terminal == 1 and deadlocks == 0
    else:
        assert terminal == 0 and deadlocks == 1
    return {"states": len(visited), "successful_terminal_states": terminal,
            "deadlocks": deadlocks, "trace": trace}


def wait_edges():
    parents = {"root": None, "a": "root", "b": "root", "c": "a"}
    edges = []
    for source in parents:
        for target in parents:
            cursor = parents[target]
            while cursor is not None:
                if cursor == source:
                    edges.append((source, target))
                    break
                cursor = parents[cursor]
    assert ("a", "root") not in edges and ("a", "b") not in edges
    assert edges == [("root", "a"), ("root", "b"), ("root", "c"), ("a", "c")]
    return edges


def main():
    result = {"model": "agent-communication-bounded-v1",
              "normal_completion": explore(False), "completion_or_stop": explore(True),
              "idle_wakeup": idle_wakeup(), "cooperative_wait": wait_protocol(True),
              "blocking_wait_counterexample": wait_protocol(False),
              "allowed_wait_edges": wait_edges(),
              "rejected_unsafe_seals": negative_witnesses()}
    output = Path(__file__).with_name("results.json")
    output.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(result, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
