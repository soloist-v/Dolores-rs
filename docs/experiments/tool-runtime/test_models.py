"""Checks the checker, counterexample sensitivity, real identity, and cost claims."""

from __future__ import annotations

import unittest

from costs import Counts, Scope, workload
from explorer import Scenario, explore
from resources import Call, State, resource_scenario
from run import scenarios


class ExplorerTests(unittest.TestCase):
    def test_shortest_counterexample(self):
        def successors(state):
            return {0: (("long", 1), ("short", 3)), 1: (("middle", 2),), 2: (("bad", 4),), 3: (("bad", 4),)}.get(state, ())
        result = explore(Scenario("shortest", 0, successors, lambda s: "bad" if s == 4 else None, True))
        self.assertEqual(result.trace, ("short", "bad"))
        self.assertTrue(result.passed)

    def test_cycles_reach_fixed_point(self):
        result = explore(Scenario("cycle", 0, lambda s: (("flip", 1 - s),), lambda _: None))
        self.assertTrue(result.exhausted)
        self.assertEqual((result.states, result.transitions), (2, 2))

    def test_budget_exhaustion_is_inconclusive(self):
        scenario = Scenario("unbounded", 0, lambda s: (("increment", s + 1),), lambda _: None)
        with self.assertRaisesRegex(RuntimeError, "inconclusive"):
            explore(scenario, max_states=4)

    def test_missing_expected_counterexample_fails(self):
        result = explore(Scenario("missing", 0, lambda _: (), lambda _: None, True))
        self.assertFalse(result.passed)


class ModelTests(unittest.TestCase):
    def test_every_positive_exhausts_and_every_negative_finds_a_counterexample(self):
        reasons = {
            "negative_scope_rebuild": "different allocation",
            "negative_scope_mutable_view_alias": "private visibility",
            "negative_scope_late_lookup": "request dispatch changed",
            "negative_scope_captured_parent": "another scope's context",
            "negative_scope_ignore_revocation": "permission revocation",
            "negative_resource_split_admission": "admitted after",
            "negative_resource_shared_cancel": "shared startup",
            "negative_resource_child_closes": "child closed",
            "negative_resource_early_cancel_release": "before the worker settled",
            "negative_resource_forget_startup": "successful shutdown",
            "negative_resource_per_waiter_start": "more than once",
            "negative_resource_early_close_reply": "successful shutdown",
            "negative_orchestration_holds_io": "permits are held by parents",
            "negative_descendant_waits_at_capacity": "awaiting descendant slots",
            "negative_execution_inferred_from_encoding": "wire encoding",
            "negative_provider_execution_skips_resource_lease": "declared resource lease",
            "negative_event_routed_to_current_tool_call": "old-generation event",
            "negative_dynamic_tools_check_then_construct": "replaced an instance",
            "negative_connection_quota_checked_without_reservation": "exceeded the root quota",
            "negative_composed_authorization_only_at_dispatch": "I/O began after revocation",
        }
        for scenario in scenarios():
            with self.subTest(scenario=scenario.name):
                result = explore(scenario)
                self.assertTrue(result.passed, result)
                if scenario.expected_failure:
                    self.assertTrue(result.trace)
                    self.assertIn(reasons[scenario.name], result.violation)
                else:
                    self.assertTrue(result.exhausted)

    def test_stalled_worker_does_not_become_successful_shutdown_at_deadline(self):
        scenario = resource_scenario("stalled")
        state = State(
            owner="draining", resource="ready", starts=1,
            calls=(Call(phase="running", lease=True), Call()),
        )
        successors = dict(scenario.successors(state))
        quarantined = successors["deadline: quarantine, report incomplete shutdown"]
        self.assertEqual(quarantined.owner, "quarantined")
        self.assertTrue(quarantined.calls[0].lease)
        self.assertIsNone(scenario.violation(quarantined))
        self.assertTrue(all(successor.owner != "closed" for successor in successors.values()))
        # An environment may stutter indefinitely without settling this worker.
        # Repeating this same valid state is a witness against unconditional
        # bounded-successful-cleanup, not a fairness proof by the explorer.
        self.assertIsNone(scenario.violation(quarantined))

    def test_resource_can_be_ready_while_owner_drains_without_new_io(self):
        scenario = resource_scenario("ready_after_gate")
        state = State(
            owner="draining", resource="starting", startup_pending=True, starts=1,
            calls=(Call(phase="waiting", lease=True), Call()),
        )
        state = dict(scenario.successors(state))["startup completes successfully"]
        self.assertEqual(state.resource, "ready")
        self.assertIsNone(scenario.violation(state))
        self.assertFalse(any("begin I/O" in label for label, _ in scenario.successors(state)))

    def test_safety_oracle_rejects_fictitious_cleanup(self):
        scenario = resource_scenario("oracle")
        state = State(owner="closed", resource="closed", calls=(Call(phase="running", lease=True), Call()))
        self.assertIsNotNone(scenario.violation(state))

    def test_async_close_is_not_success_before_hook_settlement(self):
        scenario = resource_scenario("async_close")
        state = State(owner="draining", resource="ready", starts=1)
        closing = dict(scenario.successors(state))["begin asynchronous cleanup hook"]
        self.assertEqual(closing.owner, "draining")
        self.assertTrue(closing.cleanup_pending)
        self.assertEqual(closing.closes, 1)
        done = dict(scenario.successors(closing))["cleanup hook settles; publish successful shutdown"]
        self.assertEqual(done.owner, "closed")
        self.assertFalse(done.cleanup_pending)
        self.assertEqual(done.closes, 1)


class CostTests(unittest.TestCase):
    def test_real_object_identity_and_private_copy_on_write(self):
        counts = Counts()
        root = Scope(tuple(counts.tool(i) for i in range(8)), "snapshot", counts)
        child = root.inherit()
        grandchild = child.inherit()
        self.assertIs(root.view, child.view)
        self.assertIs(child.view, grandchild.view)
        for root_tool, child_tool in zip(root.view, grandchild.view):
            self.assertIs(root_tool, child_tool)
        child.hide(3)
        self.assertIsNone(child.view[3])
        self.assertIsNotNone(root.view[3])
        self.assertIsNotNone(grandchild.view[3])
        self.assertEqual(counts.fork_reference_copies, 0)

    def test_count_formulas_for_a_grid_of_workloads(self):
        for tools in (1, 2, 17):
            for children in (1, 3, 8):
                for mutations in (0, 1, children):
                    result = workload(tools, children, mutations)["models"]
                    self.assertEqual(result["factory"]["tool_allocations"], tools * (children + 1))
                    self.assertFalse(result["factory"]["same_tool_objects"])
                    self.assertEqual(result["eager"]["tool_allocations"], tools)
                    self.assertEqual(result["eager"]["fork_reference_copies"], tools * children)
                    self.assertEqual(result["snapshot"]["tool_allocations"], tools)
                    self.assertEqual(result["snapshot"]["fork_reference_copies"], 0)
                    self.assertEqual(result["snapshot"]["mutation_reference_copies"], tools * mutations)
                    self.assertTrue(result["eager"]["same_tool_objects"])
                    self.assertTrue(result["snapshot"]["same_tool_objects"])

    def test_zero_mutations_has_no_snapshot_entry_copy(self):
        result = workload(100, 32, 0)["models"]["snapshot"]
        self.assertEqual(result["mutation_reference_copies"], 0)
        self.assertEqual(result["fork_reference_copies"], 0)


if __name__ == "__main__":
    unittest.main()
