#!/usr/bin/env python3
"""Run bounded exhaustive checks and deterministic allocation experiments."""

from __future__ import annotations

import argparse
from dataclasses import asdict
import json
from pathlib import Path

from bindings import binding_scenario, event_scenario
from costs import workloads
from composition import composition_scenario
from explorer import explore
from interning import intern_scenario, quota_scenario
from resources import resource_scenario
from scheduling import orchestration_scenario, spawn_scenario
from scopes import scope_scenario


def scenarios():
    yield scope_scenario("scope_identity_2_agents_2_tools")
    yield scope_scenario("scope_identity_3_levels_1_tool", agents=3, tools=1)
    for bug in ("rebuild", "mutable_view_alias", "late_lookup", "captured_parent", "ignore_revocation"):
        yield scope_scenario(f"negative_scope_{bug}", bug=bug)
    yield resource_scenario("resource_owner_gate")
    yield resource_scenario("resource_extra_cleanup_state", cleanup_only_on_shutdown=True)
    for bug in (
        "split_admission", "shared_cancel", "child_closes", "early_cancel_release",
        "forget_startup", "per_waiter_start",
        "early_close_reply",
    ):
        yield resource_scenario(f"negative_resource_{bug}", bug=bug)
    yield orchestration_scenario("orchestration_releases_io_budget")
    yield orchestration_scenario("negative_orchestration_holds_io", hold_io=True)
    yield spawn_scenario("descendant_capacity_fails_without_wait")
    yield spawn_scenario("negative_descendant_waits_at_capacity", wait_at_capacity=True)
    yield binding_scenario("encoding_and_execution_are_independent")
    yield binding_scenario("negative_execution_inferred_from_encoding", infer_from_encoding=True)
    yield binding_scenario("negative_provider_execution_skips_resource_lease", skip_provider_resources=True)
    yield event_scenario("events_keep_invocation_and_resource_identity")
    yield event_scenario("negative_event_routed_to_current_tool_call", route_to_current=True)
    yield intern_scenario("dynamic_tools_use_one_construction_promise")
    yield intern_scenario("negative_dynamic_tools_check_then_construct", check_then_construct=True)
    yield quota_scenario("connection_quota_reserved_before_connect")
    yield quota_scenario("negative_connection_quota_checked_without_reservation", reserve_after_connect=True)
    yield composition_scenario("composed_scope_resource_authorization")
    yield composition_scenario("negative_composed_authorization_only_at_dispatch", skip_final_authorization=True)


def report(max_states: int = 300_000) -> dict:
    results = [explore(scenario, max_states) for scenario in scenarios()]
    return {
        "schema_version": 1,
        "method": "breadth-first exhaustive exploration of explicitly finite abstractions",
        "limitations": [
            "Not a Lean proof, unbounded proof, implementation verification, or proof of aesthetic optimality.",
            "Independent small scenarios do not exhaust their unbounded combined product.",
            "No fairness or external termination assumption: bounded successful cleanup is not guaranteed.",
            "States/transitions measure checker work; allocation counters measure only the specified view workload.",
        ],
        "summary": {
            "positive_models": sum(not result.expected_failure for result in results),
            "negative_controls": sum(result.expected_failure for result in results),
            "positive_states_exhausted": sum(result.states for result in results if not result.expected_failure),
            "positive_transitions": sum(result.transitions for result in results if not result.expected_failure),
            "all_expectations_met": all(result.passed for result in results),
        },
        "checks": [{**asdict(result), "passed": result.passed} for result in results],
        "view_cost_workloads": workloads(),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="write a reproducible JSON report")
    parser.add_argument("--max-states", type=int, default=300_000)
    args = parser.parse_args()
    if args.max_states < 1:
        parser.error("--max-states must be positive")
    data = report(args.max_states)
    if args.output:
        args.output.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(data["summary"], ensure_ascii=False, indent=2))
    for result in data["checks"]:
        kind = "EXHAUSTED" if result["exhausted"] else "COUNTEREXAMPLE"
        if not result["passed"]:
            kind = "UNEXPECTED_" + kind
        print(f"{kind}: {result['name']} ({result['states']} states, {result['transitions']} edges)")
        if result["violation"]:
            print("  " + " -> ".join(result["trace"]))
    return 0 if data["summary"]["all_expectations_met"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
