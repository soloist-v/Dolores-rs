"""Instance identity, independent visibility, immutable request bindings.

Object tokens stand for allocation identity, not tool names. ``wanted`` is ghost
state: the specification's private view, updated only by that scope's actions.
"""

from __future__ import annotations

from dataclasses import dataclass, replace

from explorer import Scenario


@dataclass(frozen=True)
class Scope:
    tools: tuple[int | None, ...]
    wanted: tuple[int | None, ...]
    cell: int
    prepared: tuple[int | None, ...] | None = None
    outcome: tuple[str, int | None, int, bool] | None = None


@dataclass(frozen=True)
class State:
    scopes: tuple[Scope, ...]
    revoked: bool = False


def set_item(items: tuple, index: int, value) -> tuple:
    return items[:index] + (value,) + items[index + 1:]


def scope_scenario(
    name: str, *, agents: int = 2, tools: int = 2, bug: str | None = None,
) -> Scenario[State]:
    canonical = tuple(range(1, tools + 1))
    initial = State((Scope(canonical, canonical, 0),))

    def successors(state: State):
        if len(state.scopes) < agents:
            parent = state.scopes[-1]
            child_id = len(state.scopes)
            inherited = parent.tools
            if bug == "rebuild":
                inherited = tuple(
                    None if token is None else token + child_id * 100
                    for token in inherited
                )
            cell = parent.cell if bug == "mutable_view_alias" else child_id
            child = Scope(inherited, parent.wanted, cell)
            yield f"fork scope {child_id - 1} -> {child_id}", replace(
                state, scopes=state.scopes + (child,),
            )

        for index, scope in enumerate(state.scopes):
            for tool_index in range(tools):
                if scope.tools[tool_index] is None:
                    continue
                actual = set_item(scope.tools, tool_index, None)
                wanted = set_item(scope.wanted, tool_index, None)
                changed = list(state.scopes)
                changed[index] = replace(scope, tools=actual, wanted=wanted)
                if bug == "mutable_view_alias":
                    for other_index, other in enumerate(changed):
                        if other_index != index and other.cell == scope.cell:
                            changed[other_index] = replace(other, tools=actual)
                yield f"scope {index}: hide tool {tool_index}", replace(
                    state, scopes=tuple(changed),
                )

            if scope.prepared is None:
                declared = scope.tools
                if state.revoked:
                    declared = set_item(declared, 0, None)
                yield f"scope {index}: prepare request", replace(
                    state,
                    scopes=set_item(state.scopes, index, replace(scope, prepared=declared)),
                )
            elif scope.outcome is None:
                declared = scope.prepared[0]
                if declared is None:
                    status, token = "not_exposed", None
                elif state.revoked and bug != "ignore_revocation":
                    status, token = "denied", None
                else:
                    token = scope.tools[0] if bug == "late_lookup" else declared
                    status = "ok" if token is not None else "missing"
                target = 0 if bug == "captured_parent" else index
                outcome = (status, token, target, state.revoked)
                yield f"scope {index}: invoke tool 0", replace(
                    state,
                    scopes=set_item(state.scopes, index, replace(scope, outcome=outcome)),
                )

        if not state.revoked:
            yield "revoke permission for tool 0", replace(state, revoked=True)

    def violation(state: State):
        for index, scope in enumerate(state.scopes):
            for tool_index, token in enumerate(scope.tools):
                if token is not None and token != canonical[tool_index]:
                    return "a tool id resolved to a different allocation"
            if scope.tools != scope.wanted:
                return "private visibility changed without its owner's action"
            if scope.outcome is None:
                continue
            status, used, target, revoked = scope.outcome
            declared = scope.prepared[0]
            expected = "not_exposed" if declared is None else "denied" if revoked else "ok"
            if status != expected:
                return "request dispatch changed after prepare or bypassed permission revocation"
            if status == "ok" and (used != declared or target != index):
                return "invocation changed the tool allocation or targeted another scope's context"
        return None

    return Scenario(
        name, initial, successors, violation, bug is not None,
        (f"{agents} scopes in a parent chain, {tools} tools; one request per scope",
         "visibility can hide, permission revocation is monotonic; atomic fork/prepare/dispatch"),
    )
