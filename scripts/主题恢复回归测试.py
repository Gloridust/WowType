#!/usr/bin/env python3
"""不依赖 Fcitx 进程或图形会话的主题恢复回归测试。"""
import ast
import fcntl
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

script = Path(__file__).resolve().parents[1] / "settings" / "wowtype-config"
tree = ast.parse(script.read_text(encoding="utf-8"))
names = {"theme_snapshot", "read_theme_backup", "run_theme_backup_io", "save_theme_backup", "write_theme_backup", "apply_saved_gnome_theme", "sync_theme_dir"}
nodes = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
window = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "SettingsWindow")
nodes += [n for n in window.body if isinstance(n, ast.FunctionDef) and n.name in {"change_classicui_theme", "refresh_theme", "on_restart_fcitx"}]
class ImmediateThread:
    def __init__(self, target, daemon=False):
        self.target, self.daemon = target, daemon
    def start(self):
        self.target()


class Threading:
    Thread = ImmediateThread


class GLib:
    SOURCE_REMOVE = 0
    @staticmethod
    def idle_add(callback, *args):
        return callback(*args)


env = {"os": os, "sys": sys, "__file__": str(script), "fcntl": fcntl, "json": json, "tempfile": tempfile, "threading": Threading, "GLib": GLib,
       "log": lambda message: None,
       "THEME_LIGHT": "wowtype", "THEME_DARK": "wowtype-dark",
       "THEME_VALUES": {"Theme": "wowtype", "DarkTheme": "wowtype-dark", "UseDarkTheme": "True"},
       "CLASSICUI_URI": "classicui", "gnome_shell_settings": lambda: None,
       "GNOME_THEME_EXT": "wowtype-ext", "KIMPANEL_EXT": "kimpanel", "GNOME_EXT_OUT_OF_DATE": 4,
       "gnome_extension_info": lambda uuid: {}, "gnome_extension_loaded": lambda uuid: True}
exec(compile(ast.Module(body=nodes, type_ignores=[]), str(script), "exec"), env)


class FakeFcitx:
    def __init__(self, config):
        self.config = config.copy()
        self.calls = []
        self.ok = True
        self.get_count = 0
        self.before_get = None
        self.fail_reads = set()
        self.restart_calls = 0
        self.restart_done = None

    def get_config(self, uri, done):
        self.get_count += 1
        if self.before_get is not None:
            self.before_get(self.get_count)
        if self.get_count in self.fail_reads:
            done(None)
            return
        done(self.config)

    def set_config(self, uri, values, done):
        if not os.path.exists(env["THEME_BACKUP"]):
            raise AssertionError("Fcitx 写入前必须先持久化主题备份")
        self.calls.append(values.copy())
        if self.ok:
            self.config.update(values)
        done(self.ok)

    def restart(self, done=None):
        self.restart_calls += 1
        self.restart_done = done


class Window:
    change = env["change_classicui_theme"]
    change_classicui_theme = change
    on_restart_fcitx = env["on_restart_fcitx"]
    def __init__(self, config):
        self.fcitx = FakeFcitx(config)
        self.messages = []
        self.application = FakeApplication()
        self.application.windows = [self]
        self.refreshes = 0
        self.updated = False
        self.restart_row = FakeRow()
    def get_application(self):
        return self.application
    def toast(self, message):
        self.messages.append(message)
    def refresh_theme(self):
        self.refreshes += 1
    def confirm(self, heading, body, label, callback):
        self.confirmed = callback


class FakeApplication:
    def __init__(self):
        self.holds = 0
        self.releases = 0
        self.theme_operation_pending = False
        self.pending_theme_restart = None
        self.windows = []
        self.quit_called = False
    def hold(self):
        self.holds += 1
    def release(self):
        self.releases += 1
    def get_windows(self):
        return list(self.windows)
    def quit(self):
        self.quit_called = True


class FakeRow:
    def __init__(self):
        self.visible = True
    def set_visible(self, visible):
        self.visible = visible


class Shell:
    def __init__(self):
        self.lists = {"enabled-extensions": [], "disabled-extensions": ["wowtype-ext"]}
    def get_strv(self, key):
        return list(self.lists[key])
    def set_strv(self, key, values):
        self.lists[key] = list(values)
        return True


class ThemeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        env["THEME_BACKUP"] = os.path.join(self.tmp.name, "backup.json")
        self.original = {"Theme": "custom", "DarkTheme": "custom-dark", "UseDarkTheme": "False"}
        self.win = Window(self.original)

    def test_backup_io_is_dispatched_to_worker(self):
        captured = {}
        events = []
        class DeferredThread:
            def __init__(self, target, daemon=False):
                captured["thread"] = self
                self.target, self.daemon = target, daemon
            def start(self):
                events.append("worker-start")
                self.target()
        class DeferredThreading:
            Thread = DeferredThread
        with patch.dict(env, threading=DeferredThreading):
            env["run_theme_backup_io"](lambda: events.append("operation"), lambda error: events.append("done"))
        self.assertEqual(events, ["worker-start", "operation", "done"])
        self.assertTrue(captured["thread"].daemon)

    def test_round_trip(self):
        self.win.change(True)
        self.assertEqual(env["read_theme_backup"]()["classicui"], self.original)
        self.win.change(False)
        self.assertEqual(self.win.fcitx.config, self.original)
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_external_edit_is_preserved(self):
        self.win.change(True)
        self.win.fcitx.config["DarkTheme"] = "other"
        self.win.change(False)
        self.assertEqual(self.win.fcitx.config["DarkTheme"], "other")
        self.assertEqual(len(self.win.fcitx.calls), 1)
        self.assertTrue(os.path.exists(env["THEME_BACKUP"]))
        self.win.confirmed()
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))
        self.assertEqual(self.win.fcitx.config, {**self.original, "DarkTheme": "other"})

    def test_external_edit_during_confirmation_is_preserved(self):
        self.win.change(True)
        self.win.fcitx.config["DarkTheme"] = "other"
        self.win.change(False)
        self.win.fcitx.config["Theme"] = "newer"
        self.win.confirmed()
        self.assertEqual(self.win.fcitx.config["Theme"], "newer")
        self.assertEqual(self.win.fcitx.config["DarkTheme"], "other")
        self.assertIn("确认期间", self.win.messages[-1])
        self.win.change(False)
        self.win.confirmed()
        self.assertEqual(self.win.fcitx.config["UseDarkTheme"], "False")

    def test_missing_backup_does_not_guess(self):
        self.win.fcitx.config = env["THEME_VALUES"].copy()
        self.win.change(False)
        self.assertFalse(self.win.fcitx.calls)
        self.assertIn("没有原主题备份", self.win.messages[-1])

    def test_save_failure_does_not_change_config(self):
        with patch.dict(env, save_theme_backup=lambda config: (_ for _ in ()).throw(OSError())):
            self.win.change(True)
        self.assertFalse(self.win.fcitx.calls)

    def test_dbus_failure_keeps_backup_for_retry(self):
        self.win.fcitx.ok = False
        self.win.change(True)
        self.assertTrue(os.path.exists(env["THEME_BACKUP"]))
        self.win.change(False)
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))
        self.assertEqual(self.win.fcitx.config, self.original)

    def test_ambiguous_fcitx_write_requires_confirmation(self):
        self.win.fcitx.ok = False
        self.win.change(True)
        self.win.fcitx.config = env["THEME_VALUES"].copy()
        self.win.fcitx.ok = True
        self.win.change(False)
        self.assertEqual(len(self.win.fcitx.calls), 1)
        self.win.confirmed()
        self.assertEqual(self.win.fcitx.config, self.original)

    def test_incomplete_config_is_not_overwritten(self):
        del self.win.fcitx.config["DarkTheme"]
        self.win.change(True)
        self.assertFalse(self.win.fcitx.calls)
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_gnome_restored_when_classicui_changed(self):
        shell = Shell()
        with patch.dict(env, gnome_shell_settings=lambda: shell):
            self.win.change(True)
            self.win.fcitx.config["Theme"] = "other"
            self.win.change(False)
            self.win.confirmed()
        self.assertEqual(shell.lists["enabled-extensions"], [])
        self.assertEqual(shell.lists["disabled-extensions"], ["wowtype-ext"])
        self.assertEqual(self.win.fcitx.config["Theme"], "other")

    def test_failed_fcitx_does_not_claim_gnome_edit(self):
        shell = Shell()
        with patch.dict(env, gnome_shell_settings=lambda: shell):
            self.win.fcitx.ok = False
            self.win.change(True)
            shell.lists["disabled-extensions"] = []
            shell.lists["enabled-extensions"] = ["wowtype-ext"]
            self.win.change(False)
        self.assertEqual(shell.lists["enabled-extensions"], ["wowtype-ext"])

    def test_fcitx_changed_during_backup_is_not_overwritten(self):
        original_save = env["save_theme_backup"]
        def save_and_change(config):
            original_save(config)
            self.win.fcitx.config["Theme"] = "newer"
        with patch.dict(env, save_theme_backup=save_and_change):
            self.win.change(True)
        self.assertFalse(self.win.fcitx.calls)
        self.assertEqual(self.win.fcitx.config["Theme"], "newer")
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_rejected_gnome_restore_can_retry(self):
        class RejectOnce(Shell):
            reject = False
            def set_strv(self, key, values):
                if self.reject:
                    self.reject = False
                    return False
                return super().set_strv(key, values)
        shell = RejectOnce()
        with patch.dict(env, gnome_shell_settings=lambda: shell):
            self.win.change(True)
            shell.reject = True
            self.win.change(False)
            self.assertTrue(os.path.exists(env["THEME_BACKUP"]))
            self.win.fcitx.config["Theme"] = "wowtype"
            calls = len(self.win.fcitx.calls)
            self.win.change(False)
            self.assertEqual(len(self.win.fcitx.calls), calls)
            self.assertEqual(self.win.fcitx.config["Theme"], "wowtype")
        self.assertEqual(shell.lists["disabled-extensions"], ["wowtype-ext"])
        self.assertEqual(shell.lists["enabled-extensions"], [])
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_rejected_gnome_enable_clears_pending_write(self):
        class RejectEnable(Shell):
            def set_strv(self, key, values):
                return False
        shell = RejectEnable()
        with patch.dict(env, gnome_shell_settings=lambda: shell):
            self.win.change(True)
        self.assertEqual(env["read_theme_backup"]()["gnome"]["writes"], {})
        self.assertIn("被拒绝", self.win.messages[-1])

    def test_fcitx_external_change_after_backup_is_preserved(self):
        self.win.change(True)
        def change_between_persist_and_write(read_count):
            if read_count == 5:
                self.win.fcitx.config["Theme"] = "newer"
        self.win.fcitx.before_get = change_between_persist_and_write
        self.win.change(False)
        self.assertEqual(self.win.fcitx.config["Theme"], "newer")
        self.assertEqual(self.win.fcitx.config["DarkTheme"], self.original["DarkTheme"])
        self.assertEqual(self.win.fcitx.config["UseDarkTheme"], self.original["UseDarkTheme"])
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_restore_retry_finishes_when_fcitx_already_has_original(self):
        self.win.change(True)
        backup = env["read_theme_backup"]()
        backup["classicui_write"] = "restoring"
        env["write_theme_backup"](backup)
        self.win.fcitx.config = self.original.copy()
        calls = len(self.win.fcitx.calls)
        self.win.change(False)
        self.assertEqual(len(self.win.fcitx.calls), calls)
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))
        self.assertIn("已恢复原 Fcitx 主题", self.win.messages[-1])

    def test_final_fcitx_read_failure_remains_retryable(self):
        self.win.change(True)
        self.win.fcitx.fail_reads.add(5)
        self.win.change(False)
        self.assertEqual(env["read_theme_backup"]()["classicui_write"], "applied")
        self.win.fcitx.before_get = None
        self.win.change(False)
        self.assertEqual(self.win.fcitx.config, self.original)
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_new_restore_field_is_not_overwritten_or_discarded(self):
        self.win.change(True)
        self.win.fcitx.config["Theme"] = self.original["Theme"]
        def change_before_final_read(count):
            if count == 6:
                self.win.fcitx.config["Theme"] = "wowtype"
        self.win.fcitx.before_get = change_before_final_read
        self.win.change(False)
        self.win.confirmed()
        self.assertEqual(self.win.fcitx.config, env["THEME_VALUES"])
        self.assertTrue(os.path.exists(env["THEME_BACKUP"]))
        self.assertEqual(env["read_theme_backup"]()["classicui_write"], "applied")
        self.assertEqual(env["read_theme_backup"]()["conflicts"], {"Theme": "wowtype"})
        self.win.fcitx.before_get = None
        calls = len(self.win.fcitx.calls)
        self.win.change(False)
        self.assertEqual(len(self.win.fcitx.calls), calls)
        self.assertTrue(hasattr(self.win, "confirmed"))
        self.win.confirmed()
        self.assertEqual(self.win.fcitx.config, {**self.original, "Theme": "wowtype"})
        self.assertIn("已保留当前 Fcitx 主题", self.win.messages[-1])
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_recorded_conflict_returned_to_original_is_reported_as_restored(self):
        self.win.change(True)
        self.win.fcitx.config["Theme"] = self.original["Theme"]
        def change_before_final_read(count):
            if count == 6:
                self.win.fcitx.config["Theme"] = "wowtype"
        self.win.fcitx.before_get = change_before_final_read
        self.win.change(False)
        self.win.confirmed()
        self.assertEqual(env["read_theme_backup"]()["conflicts"], {"Theme": "wowtype"})

        self.win.fcitx.config["Theme"] = self.original["Theme"]
        self.win.fcitx.before_get = None
        self.win.change(False)
        self.win.confirmed()

        self.assertEqual(self.win.fcitx.config, self.original)
        self.assertIn("已恢复原 Fcitx 主题", self.win.messages[-1])
        self.assertFalse(os.path.exists(env["THEME_BACKUP"]))

    def test_pending_write_excludes_another_window(self):
        class DeferredFcitx(FakeFcitx):
            def set_config(self, uri, values, done):
                self.pending = (values, done)
        self.win.fcitx = DeferredFcitx(self.original)
        self.win.change(True)
        self.assertEqual(self.win.application.holds, 1)
        self.assertEqual(self.win.application.releases, 0)
        other = Window(self.original)
        other.change(False)
        self.assertIn("正在进行", other.messages[-1])
        self.assertTrue(os.path.exists(env["THEME_BACKUP"]))
        reopened = Window(self.original)
        reopened.application = self.win.application
        self.win.application.windows = [reopened]
        restart_events = []
        self.win.application.pending_theme_restart = lambda: restart_events.append(
            "after-theme-completion" if not self.win.application.theme_operation_pending else "too-early")
        values, done = self.win.fcitx.pending
        self.win.fcitx.config.update(values)
        done(True)
        self.assertEqual(self.win.application.releases, 1)
        self.assertIn("已启用 WowType 全局主题", reopened.messages[-1])
        self.assertEqual(reopened.refreshes, 1)
        self.assertEqual(restart_events, ["after-theme-completion"])
        other.fcitx.config = self.win.fcitx.config.copy()
        other.change(False)
        self.assertEqual(other.fcitx.config, self.original)

    def test_update_restart_waits_for_theme_operation(self):
        app = self.win.application
        app.theme_operation_pending = True
        self.win.on_restart_fcitx(None)
        self.assertEqual(self.win.fcitx.restart_calls, 0)
        self.assertIn("主题操作正在进行", self.win.messages[-1])

        app.theme_operation_pending = False
        self.win.updated = True
        self.win.on_restart_fcitx(None)
        self.assertEqual(self.win.fcitx.restart_calls, 1)
        app.theme_operation_pending = True
        self.win.fcitx.restart_done(True)
        self.assertIsNotNone(app.pending_theme_restart)
        self.assertIn("主题恢复完成后", self.win.messages[-1])
        with patch.object(os, "execv") as execv:
            app.theme_operation_pending = False
            app.pending_theme_restart()
            self.assertTrue(app.quit_called)
            execv.assert_called_once()

    def test_uncertain_fcitx_restore_never_retries_write(self):
        self.win.change(True)
        self.win.fcitx.ok = False
        self.win.change(False)
        calls = len(self.win.fcitx.calls)
        self.win.fcitx.ok = True
        self.win.change(False)
        self.assertEqual(len(self.win.fcitx.calls), calls)
        self.assertIn("结果未知", self.win.messages[-1])

    def test_uncertain_gnome_write_keeps_backup(self):
        shell = Shell()
        with patch.dict(env, gnome_shell_settings=lambda: shell):
            self.win.change(True)
            backup = env["read_theme_backup"]()
            backup["gnome"]["writes"]["enabled"] = "pending"
            env["write_theme_backup"](backup)
            self.win.change(False)
        self.assertTrue(os.path.exists(env["THEME_BACKUP"]))
        self.assertIn("结果未知", self.win.messages[-1])

    def test_gnome_change_before_enable_is_preserved(self):
        shell = Shell()
        with patch.dict(env, gnome_shell_settings=lambda: shell):
            env["save_theme_backup"](self.original)
            backup = env["read_theme_backup"]()
            shell.lists["disabled-extensions"] = []
            shell.lists["enabled-extensions"] = ["wowtype-ext"]
            message = env["apply_saved_gnome_theme"](backup)
        self.assertIn("已在别处修改", message)
        self.assertEqual(shell.lists["enabled-extensions"], ["wowtype-ext"])
        self.assertEqual(env["read_theme_backup"]()["gnome"]["writes"], {})

    def test_invalid_backup_is_rejected(self):
        with open(env["THEME_BACKUP"], "w", encoding="utf-8") as f:
            json.dump({"classicui": self.original, "classicui_write": "applied", "gnome": {"original": ["enabled", "disabled"], "writes": {}}}, f)
        self.win.change(False)
        self.assertIn("无法读取", self.win.messages[-1])

    def test_older_backup_defaults_to_no_recorded_conflicts(self):
        with open(env["THEME_BACKUP"], "w", encoding="utf-8") as f:
            json.dump({"classicui": self.original, "classicui_write": "applied", "gnome": None}, f)
        self.assertEqual(env["read_theme_backup"]()["conflicts"], {})

    def test_failed_refresh_restores_confirmed_switch(self):
        class Row:
            active = False
            def set_subtitle(self, text): pass
            def set_sensitive(self, value): pass
            def handler_block(self, handler): pass
            def handler_unblock(self, handler): pass
            def set_active(self, value): self.active = value
        class Fcitx:
            def get_config(self, uri, done): done(None)
        win = type("RefreshWindow", (), {})()
        win.fcitx, win.theme_row, win.theme_handler, win.theme_confirmed = Fcitx(), Row(), 1, True
        env["refresh_theme"](win)
        self.assertTrue(win.theme_row.active)


if __name__ == "__main__":
    unittest.main()
