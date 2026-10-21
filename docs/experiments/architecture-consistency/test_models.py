import unittest

from model import command_model, edit_model, external_effect_ambiguity, refresh_model


class ArchitectureContracts(unittest.TestCase):
    def test_atomic_command_receipt_survives_retry_and_crash(self):
        self.assertTrue(command_model()["passed"])

    def test_separate_receipt_has_a_counterexample(self):
        self.assertFalse(command_model(atomic=False)["passed"])

    def test_subscribe_first_and_dirty_watermark_converge(self):
        result = refresh_model()
        self.assertTrue(result["passed"])
        self.assertGreater(result["terminal_states"], 0)

    def test_initial_query_before_subscription_can_miss_a_change(self):
        self.assertFalse(refresh_model(subscribe_first=False)["passed"])

    def test_old_query_cannot_clear_a_new_invalidation(self):
        self.assertFalse(refresh_model(preserve_dirty=False)["passed"])

    def test_context_edit_checks_its_origin_and_commits_its_receipt(self):
        self.assertTrue(edit_model()["passed"])

    def test_context_edit_cannot_target_the_next_run(self):
        self.assertFalse(edit_model(check_version=False)["passed"])

    def test_context_edit_and_receipt_need_one_transaction(self):
        self.assertFalse(edit_model(atomic=False)["passed"])

    def test_generic_remote_effect_cannot_be_recovered_exactly_once(self):
        self.assertTrue(external_effect_ambiguity()["local_observations_equal"])


if __name__ == "__main__":
    unittest.main()
