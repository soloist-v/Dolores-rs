"""Compose scope dispatch with resource admission, startup, I/O and shutdown.

This checks a boundary that isolated models miss: revocation between binding
resolution and the final I/O start. Structural state changes, not display labels,
identify the admission and execution linearization points.
"""

from __future__ import annotations

from dataclasses import dataclass, replace

from explorer import Scenario
from resources import State as ResourceState, resource_scenario, updated_call
from scopes import State as ScopeState, scope_scenario


@dataclass(frozen=True)
class State:
    scopes: ScopeState
    resource: ResourceState
    began_after_revocation: bool = False


def composition_scenario(name: str, *, skip_final_authorization: bool = False) -> Scenario[State]:
    scopes = scope_scenario("scope_component", agents=2, tools=1)
    resource = resource_scenario("resource_component")

    def successors(state: State):
        for label, after in scopes.successors(state.scopes):
            if state.resource.owner == "open":
                yield label, replace(state, scopes=after)
        for label, after in resource.successors(state.resource):
            allowed = True
            revoked_start = False
            for index, (before_call, after_call) in enumerate(zip(state.resource.calls, after.calls)):
                if before_call.phase == "new" and after_call.phase == "waiting":
                    if index >= len(state.scopes.scopes):
                        allowed = False
                        break
                    binding = state.scopes.scopes[index].outcome
                    if binding is None or binding[0] != "ok":
                        allowed = False
                        break
                    if state.scopes.revoked:
                        after = updated_call(after, index, replace(after_call, phase="done", cancelled=True, lease=False))
                        label = f"call {index}: permission denied at admission"
                if before_call.phase == "waiting" and after_call.phase == "running" and state.scopes.revoked:
                    if skip_final_authorization:
                        revoked_start = True
                    else:
                        after = updated_call(after, index, replace(after_call, phase="done", cancelled=True, lease=False))
                        label = f"call {index}: permission denied at final I/O gate"
            if allowed:
                yield label, replace(state, resource=after, began_after_revocation=revoked_start)

    def violation(state: State):
        if error := scopes.violation(state.scopes):
            return error
        if error := resource.violation(state.resource):
            return error
        if state.began_after_revocation:
            return "authorization at dispatch became stale while awaiting the resource; I/O began after revocation"
        return None

    return Scenario(
        name, State(scopes.initial, resource.initial), successors, violation,
        skip_final_authorization,
        ("two scopes, one tool, one resource, one request and call per scope",
         "scope and resource interleavings are composed; other models are still checked separately",
         "revocation and final I/O admission have ordered atomic commit points"),
    )
