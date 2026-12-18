"""Local adapter wiring fixtures; no provider or render subprocess starts."""

import json
import os
import sys
import tempfile
import unittest
from contextlib import ExitStack
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, os.path.dirname(__file__))
import codex_judge as adapter


class CodexAdapterWiringTests(unittest.TestCase):
    def test_ordinary_installed_route_uses_maintained_command_consumer(self):
        with patch.object(adapter.shutil, "which", return_value="C:\\npm\\codex.cmd"), \
                patch.object(adapter.provider_child_launch, "command", return_value=["node", "codex.js"]) as command:
            prefix, env = adapter._child_route(None)
        self.assertEqual(prefix, ["node", "codex.js"])
        self.assertIsInstance(env, dict)
        self.assertEqual(command.call_args.args[0]["executable"], "C:\\npm\\codex.cmd")
        self.assertIsNone(command.call_args.args[0]["entrypoint"])

    def test_admitted_route_never_resolves_path(self):
        launch = {"executable": "/admitted/codex", "entrypoint": None,
                  "environment": {"PATH": "/admitted"}}
        with patch.object(adapter.shutil, "which", side_effect=AssertionError("PATH fallback")), \
                patch.object(adapter.provider_child_launch, "command", return_value=["/admitted/codex"]), \
                patch.object(adapter.provider_child_launch, "environment", return_value={"PATH": "/admitted"}):
            self.assertEqual(adapter._child_route(launch)[0], ["/admitted/codex"])

    def test_project_bundle_is_retained_but_model_cwd_is_neutral_and_removed(self):
        with tempfile.TemporaryDirectory() as project, tempfile.TemporaryDirectory() as temporary:
            staging = os.path.join(project, "audit-bundle")
            render = os.path.join(project, "sample.mp4")
            Path(render).write_bytes(b"synthetic")
            args = SimpleNamespace(render=render, max_frames=1, width=64,
                                   timeout=5, bundle_dir=staging, keep_bundle=True,
                                   perception=None, mode="global", windows=None,
                                   fps=None, intent="inspect", window_reason=None,
                                   cli_model="gpt-6.1-sol")
            observed = {}

            def frames(_render, directory, *_args, **_kwargs):
                os.makedirs(directory, exist_ok=True)
                path = os.path.join(directory, "f1.jpg")
                Path(path).write_bytes(b"frame")
                return [{"path": path, "time_ms": 0}]

            def invoke(_launch, _sys, _user, _model, paths, cwd, _timeout):
                observed["cwd"] = cwd
                observed["paths"] = paths
                observed["frame_bytes"] = Path(paths[0]).read_bytes()
                observed["files"] = sorted(
                    os.path.relpath(os.path.join(root, name), cwd)
                    for root, _, names in os.walk(cwd) for name in names)
                return None, {"available": False}, "native pending"

            with patch.object(adapter, "_job_temp", return_value=temporary), \
                    patch.object(adapter.judge, "probe_duration_s", return_value=1.0), \
                    patch.object(adapter.cli_judge, "resolve_perception", return_value=({}, "fixture", [])), \
                    patch.object(adapter.judge, "sanity_check_perception"), \
                    patch.object(adapter.judge, "extract_frames", side_effect=frames), \
                    patch.object(adapter.judge, "build_prompts", return_value=("system", "user")), \
                    patch.object(adapter, "invoke_codex", side_effect=invoke):
                receipt = adapter.review(args, None)
            self.assertEqual(receipt["status"], "not_run")
            self.assertEqual(receipt["bundle_dir"], staging)
            self.assertEqual(observed["files"], ["frames/f1.jpg"])
            self.assertEqual(observed["frame_bytes"], b"frame")
            self.assertTrue(os.path.commonpath((temporary, observed["cwd"])) == temporary)
            self.assertFalse(os.path.exists(observed["cwd"]))
            self.assertTrue(os.path.isfile(os.path.join(staging, "frames", "f1.jpg")))

    def _cleanup_case(self, failure=None, missing=False, exception=False, keep=False):
        with tempfile.TemporaryDirectory() as project, tempfile.TemporaryDirectory() as temporary:
            render = Path(project, "sample.mp4")
            render.write_bytes(b"synthetic")
            args = SimpleNamespace(render=str(render), max_frames=1, width=64,
                                   timeout=5, bundle_dir=None, keep_bundle=keep,
                                   perception=None, mode="global", windows=None,
                                   fps=None, intent="inspect", window_reason=None,
                                   cli_model="fixture")
            observed = {}

            def frames(_render, directory, *_args, **_kwargs):
                os.makedirs(directory, exist_ok=True)
                path = Path(directory, "f1.jpg")
                path.write_bytes(b"synthetic frame")
                observed["staging"] = str(path.parent.parent)
                return [{"path": str(path), "time_ms": 0}]

            def invoke(_launch, _sys, _user, _model, _paths, cwd, _timeout):
                observed["execution"] = cwd
                if exception:
                    raise ValueError("original fixture failure")
                return {"fixture": True}, {"available": True}, None

            real_remove = adapter.shutil.rmtree
            def remove(path, *pos, **kw):
                if path == observed.get(failure):
                    raise PermissionError("synthetic lock")
                if missing and path == observed.get("execution"):
                    real_remove(path)
                    raise FileNotFoundError(path)
                return real_remove(path, *pos, **kw)

            with ExitStack() as stack:
                for obj, name, kwargs in [
                    (adapter, "_job_temp", {"return_value": temporary}),
                    (adapter.judge, "probe_duration_s", {"return_value": 1.0}),
                    (adapter.cli_judge, "resolve_perception", {"return_value": ({}, "fixture", [])}),
                    (adapter.judge, "sanity_check_perception", {}),
                    (adapter.judge, "extract_frames", {"side_effect": frames}),
                    (adapter.judge, "build_prompts", {"return_value": ("system", "user")}),
                    (adapter, "invoke_codex", {"side_effect": invoke}),
                    (adapter.cli_judge, "post_filter_review", {"return_value": ({"verdict": "ok"}, {})}),
                    (adapter.cli_judge, "detect_frame_read_failure", {"return_value": (False, None)}),
                    (adapter.shutil, "rmtree", {"side_effect": remove}),
                ]:
                    stack.enter_context(patch.object(obj, name, **kwargs))
                if exception:
                    with self.assertRaises(adapter.CleanupError) as caught:
                        adapter.review(args, None)
                    self.assertIsInstance(caught.exception.original, ValueError)
                    self.assertIs(caught.exception.__cause__, caught.exception.original)
                    self.assertEqual(caught.exception.retained["execution_bundle_dir"], observed["execution"])
                    self.assertFalse(os.path.exists(observed["staging"]))
                    return
                receipt = adapter.review(args, None)
            self.assertEqual(receipt["status"], "completed")
            self.assertEqual(receipt["review"], {"verdict": "ok"})
            for kind, key in (("execution", "execution_bundle_dir"), ("staging", "bundle_dir")):
                retained = kind == failure or (kind == "staging" and keep)
                self.assertEqual(os.path.exists(observed[kind]), retained)
                self.assertEqual(receipt[key], observed[kind] if retained else None)
            if failure:
                self.assertTrue(any("remove" in warning for warning in receipt["warnings"]))
            else:
                self.assertEqual(receipt["warnings"], [])

    def test_owned_cleanup_success_and_already_absent(self):
        self._cleanup_case()
        self._cleanup_case(missing=True)

    def test_cleanup_failure_reports_each_retained_directory(self):
        self._cleanup_case(failure="execution")
        self._cleanup_case(failure="staging")

    def test_keep_bundle_preserves_staging_but_cleans_execution(self):
        self._cleanup_case(keep=True)

    def test_cleanup_failure_preserves_original_exception_and_other_cleanup(self):
        self._cleanup_case(failure="execution", exception=True)

    def test_frame_preparation_cleanup_failure_retains_original_and_cleans_staging(self):
        with tempfile.TemporaryDirectory() as temporary:
            render = Path(temporary, "sample.mp4")
            render.write_bytes(b"synthetic")
            args = SimpleNamespace(render=str(render), max_frames=1, width=64,
                                   timeout=5, bundle_dir=None, keep_bundle=False,
                                   perception=None, mode="global", windows=None,
                                   fps=None, intent="inspect", window_reason=None,
                                   cli_model="fixture")
            observed = {}
            def frames(_render, directory, *_args, **_kwargs):
                observed["staging"] = str(Path(directory).parent)
                return [{"path": str(Path(directory, "f.jpg")), "time_ms": 0}]
            original = ValueError("original frame failure")
            failure = adapter.codex_judge_runtime.FrameCleanupError("/retained/owned", original)
            with patch.object(adapter, "_job_temp", return_value=temporary), \
                    patch.object(adapter.judge, "probe_duration_s", return_value=1.0), \
                    patch.object(adapter.cli_judge, "resolve_perception", return_value=({}, "fixture", [])), \
                    patch.object(adapter.judge, "sanity_check_perception"), \
                    patch.object(adapter.judge, "extract_frames", side_effect=frames), \
                    patch.object(adapter.codex_judge_runtime, "prepare_neutral_frames", side_effect=failure):
                with self.assertRaises(adapter.CleanupError) as caught:
                    adapter.review(args, None)
            self.assertIs(caught.exception.original, original)
            self.assertEqual(caught.exception.retained, {"execution_bundle_dir": "/retained/owned"})
            self.assertFalse(os.path.exists(observed["staging"]))

    def test_frame_copy_failure_reports_unremoved_execution_directory(self):
        runtime = adapter.codex_judge_runtime
        with tempfile.TemporaryDirectory() as project, tempfile.TemporaryDirectory() as temporary:
            Path(project, "frame.jpg").write_bytes(b"synthetic")
            real_remove = runtime.shutil.rmtree
            def remove(path, *args, **kwargs):
                if Path(path).name.startswith("codex_judge_exec_"):
                    raise PermissionError("synthetic lock")
                return real_remove(path, *args, **kwargs)
            with patch.object(runtime.shutil, "copyfileobj", side_effect=OSError("copy failed")), \
                    patch.object(runtime.shutil, "rmtree", side_effect=remove):
                with self.assertRaises(runtime.FrameCleanupError) as caught:
                    runtime.prepare_neutral_frames(project, ["frame.jpg"], temporary)
            self.assertEqual(str(caught.exception.original), "codex_frame_copy_failed")
            self.assertTrue(os.path.isdir(caught.exception.retained_directory))

    def test_future_cli_version_does_not_fail_capability_admission(self):
        help_text = " ".join(adapter.codex_judge_policy.TRANSPORT_FLAGS)
        with patch.object(adapter, "NATIVE_ADMISSION_VERIFIED", True), \
                patch.object(adapter, "_child_route", return_value=(["codex"], None)), \
                patch.object(adapter.shutil, "which", return_value="/bin/codex"), \
                patch.object(adapter.codex_judge_runtime, "run_bounded",
                             side_effect=[b"codex-cli 0.161.0", help_text.encode()]), \
                patch.object(adapter.codex_judge_runtime, "premodel_probe",
                             return_value={"effective_policy": True}) as probe:
            result = adapter.detect(None)
        self.assertTrue(result["judge_ready"])
        self.assertEqual(result["version"], "codex-cli 0.161.0")
        self.assertFalse(os.path.exists(probe.call_args.args[2]))
        self.assertLessEqual(probe.call_args.args[4], 5.0)
        self.assertGreater(probe.call_args.kwargs["deadline_s"], adapter.time.monotonic())

    def test_detect_refuses_failed_effective_policy_and_cleans_owned_tmp(self):
        help_text = " ".join(adapter.codex_judge_policy.TRANSPORT_FLAGS)
        with patch.object(adapter, "NATIVE_ADMISSION_VERIFIED", True), \
                patch.object(adapter, "_child_route", return_value=(["codex"], None)), \
                patch.object(adapter.shutil, "which", return_value="/bin/codex"), \
                patch.object(adapter.codex_judge_runtime, "run_bounded",
                             side_effect=[b"codex-cli 0.162.0", help_text.encode()]), \
                patch.object(adapter.codex_judge_runtime, "premodel_probe",
                             side_effect=adapter.codex_judge_runtime.ProbeError(
                                 "codex_effective_policy_mcp_value")) as probe:
            result = adapter.detect(None)
        self.assertFalse(result["judge_ready"])
        self.assertEqual(result["availability_reason"], "codex_effective_policy_mcp_value")
        self.assertFalse(os.path.exists(probe.call_args.args[2]))

    def test_review_readiness_checks_each_reported_blocker_before_a_turn(self):
        # D-0024 retained names and failure categories only. Reconstruct the
        # protocol responses with synthetic values and no installed CLI.
        policy = adapter.codex_judge_policy
        runtime = adapter.codex_judge_runtime
        mcp = ("mcp_connection_sharing", "mcp_lazy_stdio_startup", "mcp_shared_repl_cwd")
        compatible = """api_key_cyber_access_programs bedrock_setup_wizard cli_daybreak
            code_mode_host_output_truncation code_mode_interrupt concurrent_reasoning_summaries
            gateway_setup_wizard gcp_setup_wizard omit_skill_descriptions reasoning_effort_override
            tui_workspace unified_image_budget""".split()
        unqualified = """command_sessions_world_state daemon_updates defer_async_user_messaging
            defer_goal_tools deferred_tool_world_state guardian_include_additional_context
            hide_model_catalog_in_context incremental_tools incremental_tools_legacy
            incremental_tools_legacy_gcp mcp_oauth_refresh_coordination model_catalog_in_context
            model_catalog_lookup pets pets_creation prediction_preserve_parent_tools
            retain_client_tool_outputs""".split()
        outputs = [b"codex-cli 0.177.4", " ".join(policy.TRANSPORT_FLAGS).encode(),
                   json.dumps({"models": [{"slug": adapter.DEFAULT_CLI_MODEL,
                                           "supported_in_api": True,
                                           "input_modalities": ["image"]}]}).encode()]

        def read(argv, cwd, *args, include_features=False, **kwargs):
            if not include_features:
                return {"config": {"mcp_servers": {}, "features": {
                    "api_key_cyber_access_programs": True, **dict.fromkeys(mcp, True)}}}
            for name in mcp:
                self.assertIn(f"features.{name}=false", argv)
            self.assertFalse(any("api_key_cyber_access_programs" in arg for arg in argv))
            features = dict.fromkeys(policy._DISABLED_FEATURES, False)
            features.update(dict.fromkeys(mcp, case == "reported"))
            features["api_key_cyber_access_programs"] = ({"enabled": True}
                                                         if case == "shape" else True)
            leaves = [item.split("=", 1)[0] for item in argv if "=" in item]
            origins = {leaf + (".enabled" if leaf.removeprefix("features.")
                               in policy._STRUCTURED_FEATURES else ""):
                       {"name": {"type": "sessionFlags"}} for leaf in leaves}
            if case == "overridden":
                origins["features." + mcp[0]]["name"]["type"] = "user"
            notify = ["private-command"] if case in ("reported", "notify") else []
            config = {"model_catalog_json": os.path.join(cwd, "model-catalog.json"),
                      "web_search": "disabled", "cloud": {"skills": {"enabled": False}},
                      "features": features, "mcp_servers": {}, "notify": notify}
            states = {**features, **dict.fromkeys(compatible, True)}
            if case in ("reported", "unsupported"):
                states.update(dict.fromkeys(unqualified, True))
            if case in ("reported", "removed"):
                states.update(worktrees=True, realtime_conversation=True)
            if case == "missing":
                del states[mcp[0]]
            inventory = [{"name": name, "enabled": value, "defaultEnabled": True}
                         for name, value in states.items()]
            hooks = {"cwd": cwd, "hooks": [], "warnings": [], "errors": []}
            if case == "hooks":
                hooks["warnings"].append("private-warning")
            return {"origins": origins, "config": config}, inventory, {"data": [hooks]}

        for case, code, terms in (
                ("reported", "codex_effective_policy_unknown_enabled_feature",
                 ("MCP", "notify", "realtime_conversation", "worktrees", "unsupported")),
                ("notify", "codex_effective_policy_extension_config", ("notify",)),
                ("removed", "codex_feature_inventory_disabled_enabled", ("worktrees",)),
                ("unsupported", "codex_feature_inventory_unknown_enabled", ("unsupported",)),
                ("shape", "codex_effective_policy_unsupported_feature_shape", ("format",)),
                ("missing", "codex_effective_policy_mcp_transport", ("MCP",)),
                ("overridden", "codex_effective_policy_mcp_transport", ("MCP",)),
                ("hooks", "codex_hook_inventory_warnings_or_errors", ("hooks",)),
                ("compatible", None, ())):
            with self.subTest(case=case), ExitStack() as stack:
                stack.enter_context(patch.object(adapter.shutil, "which", return_value="/fixture"))
                stack.enter_context(patch.object(adapter, "_child_route", return_value=(["fixture"], {})))
                stack.enter_context(patch.object(runtime, "run_bounded", side_effect=outputs))
                stack.enter_context(patch.object(runtime, "verify_default_local_environment"))
                stack.enter_context(patch.object(runtime, "config_read", side_effect=read))
                turn = stack.enter_context(patch.object(runtime, "exec_review"))
                result = adapter.detect()
                turn.assert_not_called()
                self.assertEqual(result["judge_ready"], code is None)
                self.assertEqual(result.get("capability_error"), code)
                self.assertNotIn("private-", repr(result))
                if code is None:
                    self.assertIsNone(result["availability_reason"])
                for term in terms:
                    self.assertIn(term, result["availability_reason"])

    def test_detect_before_native_admission_never_starts_app_server(self):
        help_text = " ".join(adapter.codex_judge_policy.TRANSPORT_FLAGS)
        with patch.object(adapter, "NATIVE_ADMISSION_VERIFIED", False), \
                patch.object(adapter, "_child_route", return_value=(["codex"], None)), \
                patch.object(adapter.shutil, "which", return_value="/bin/codex"), \
                patch.object(adapter.codex_judge_runtime, "run_bounded",
                             side_effect=[b"codex-cli 0.162.0", help_text.encode()]), \
                patch.object(adapter.codex_judge_runtime, "premodel_probe") as probe:
            result = adapter.detect(None)
        self.assertFalse(result["judge_ready"])
        probe.assert_not_called()

    def test_frame_read_failure_is_not_reported_as_watched(self):
        with tempfile.TemporaryDirectory() as project, tempfile.TemporaryDirectory() as temporary:
            render = os.path.join(project, "sample.mp4")
            Path(render).write_bytes(b"synthetic")
            args = SimpleNamespace(render=render, max_frames=1, width=64,
                                   timeout=5, bundle_dir=os.path.join(project, "bundle"),
                                   keep_bundle=False, perception=None, mode="global",
                                   windows=None, fps=None, intent="inspect", window_reason=None,
                                   cli_model="gpt-6.1-sol")
            def frames(_render, directory, *_args, **_kwargs):
                os.makedirs(directory, exist_ok=True)
                path = os.path.join(directory, "f1.jpg")
                Path(path).write_bytes(b"frame")
                return [{"path": path, "time_ms": 0}]
            with patch.object(adapter, "_job_temp", return_value=temporary), \
                    patch.object(adapter.judge, "probe_duration_s", return_value=1.0), \
                    patch.object(adapter.cli_judge, "resolve_perception", return_value=({}, "fixture", [])), \
                    patch.object(adapter.judge, "sanity_check_perception"), \
                    patch.object(adapter.judge, "extract_frames", side_effect=frames), \
                    patch.object(adapter.judge, "build_prompts", return_value=("system", "user")), \
                    patch.object(adapter, "invoke_codex", return_value=({"verdict": "pass"},
                                                                         {"available": True}, None)), \
                    patch.object(adapter.cli_judge, "post_filter_review", return_value=({}, {})), \
                    patch.object(adapter.cli_judge, "detect_frame_read_failure",
                                 return_value=(True, "frame unavailable")):
                receipt = adapter.review(args, None)
            self.assertEqual(receipt["status"], "error")
            self.assertFalse(receipt["backend"]["watched"])
            self.assertEqual(receipt["backend"]["frames_sent"], 1)

    def test_selected_image_model_flows_through_probe_and_review(self):
        with patch.object(adapter, "NATIVE_ADMISSION_VERIFIED", True), \
                patch.object(adapter, "detect", return_value={"judge_ready": True}), \
                patch.object(adapter, "_child_route", return_value=(["codex"], None)), \
                patch.object(adapter.codex_judge_runtime, "premodel_probe",
                             return_value={"model": "vision-fixture", "effective_policy": True}) as probe, \
                patch.object(adapter.codex_judge_runtime, "exec_review",
                             return_value=({"verdict": "pass"}, {})) as review:
            result, _, reason = adapter.invoke_codex(
                None, "system", "user", "vision-fixture", ["/tmp/frame.jpg"],
                "/tmp/neutral", 5)
        self.assertEqual(result, {"verdict": "pass"})
        self.assertIsNone(reason)
        self.assertEqual(probe.call_args.args[-1], "vision-fixture")
        self.assertEqual(review.call_args.args[0], ["codex"])


if __name__ == "__main__":
    unittest.main()
