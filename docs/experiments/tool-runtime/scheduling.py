"""Wait-for cycles caused by holding budgets while spawning descendants."""

from __future__ import annotations

from dataclasses import dataclass, replace

from explorer import Scenario


@dataclass(frozen=True)
class State:
    parents: tuple[str, str] = ("new", "new")
    children: tuple[str, str] = ("absent", "absent")


def orchestration_scenario(name: str, *, hold_io: bool = False) -> Scenario[State]:
    def successors(state: State):
        used = sum(child == "running" for child in state.children)
        if hold_io:
            used += sum(parent == "waiting" for parent in state.parents)
        for index, parent in enumerate(state.parents):
            if parent == "new" and (not hold_io or used < 2):
                parents, children = list(state.parents), list(state.children)
                parents[index], children[index] = "waiting", "ready"
                yield f"orchestration {index}: spawn and wait", State(tuple(parents), tuple(children))
            if state.children[index] == "ready" and used < 2:
                children = list(state.children)
                children[index] = "running"
                yield f"child {index}: acquire I/O permit", replace(state, children=tuple(children))
            if state.children[index] == "running":
                children = list(state.children)
                children[index] = "done"
                yield f"child {index}: finish I/O", replace(state, children=tuple(children))
            if parent == "waiting" and state.children[index] == "done":
                parents = list(state.parents)
                parents[index] = "done"
                yield f"orchestration {index}: return", replace(state, parents=tuple(parents))

    def violation(state: State):
        if state.parents != ("done", "done") and not tuple(successors(state)):
            return "all I/O permits are held by parents waiting for their children"
        return None

    return Scenario(
        name, State(), successors, violation, hold_io,
        ("two orchestration calls and two I/O permits; ready workers can settle",
         "checks reachable deadlock, not scheduling fairness"),
    )


@dataclass(frozen=True)
class SpawnState:
    stages: tuple[str, str] = ("request", "request")
    used: int = 2


def spawn_scenario(name: str, *, wait_at_capacity: bool = False) -> Scenario[SpawnState]:
    def successors(state: SpawnState):
        for index, stage in enumerate(state.stages):
            stages = list(state.stages)
            if stage in {"request", "waiting_capacity"}:
                if state.used < 2:
                    stages[index] = "child_running"
                    yield f"branch {index}: reserve descendant slot", SpawnState(tuple(stages), state.used + 1)
                elif stage == "request":
                    stages[index] = "waiting_capacity" if wait_at_capacity else "capacity_error"
                    yield f"branch {index}: capacity exhausted", SpawnState(tuple(stages), state.used)
            elif stage == "child_running":
                stages[index] = "child_done"
                yield f"branch {index}: descendant completes", SpawnState(tuple(stages), state.used - 1)
            elif stage in {"child_done", "capacity_error"}:
                stages[index] = "done"
                yield f"branch {index}: finish or handle capacity error", SpawnState(tuple(stages), state.used - 1)

    def violation(state: SpawnState):
        if not 0 <= state.used <= 2:
            return "descendant budget escaped its bounds"
        if state.stages != ("done", "done") and not tuple(successors(state)):
            return "branches retain all descendant slots while awaiting descendant slots"
        return None

    return Scenario(
        name, SpawnState(), successors, violation, wait_at_capacity,
        ("two already-active child agents, two total descendant slots",
         "at capacity, failure is an explicit recoverable result in the corrected model"),
    )
