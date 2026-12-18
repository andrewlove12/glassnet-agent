import unittest
from scripts.validate_release_manifest import expected_names, validate

class ReleaseManifestTests(unittest.TestCase):
    def test_exact_contract(self):
        self.assertEqual(validate(expected_names("1.0.6"), "1.0.6"), [])
    def test_107_uses_exe_windows_name(self):
        self.assertIn("glassnet-agent-1.0.7-windows-x64.exe", expected_names("1.0.7"))
        self.assertEqual(validate(expected_names("1.0.7"), "1.0.7"), [])

    def test_rejects_extra_tray_and_wrong_windows_extension(self):
        names = expected_names("1.0.6") | {"glassnet-tray-windows-x64.exe"}
        self.assertTrue(validate(names, "1.0.6"))
        names = (names - {"glassnet-agent-1.0.6-windows-x64"}) | {"glassnet-agent-1.0.6-windows-x64.exe"}
        self.assertTrue(validate(names, "1.0.6"))
    def test_rejects_wrong_version(self):
        self.assertTrue(validate(expected_names("1.0.5"), "1.0.6"))
    def test_rejects_duplicate(self):
        names = list(expected_names("1.0.6"))
        self.assertTrue(validate(names + [names[0]], "1.0.6"))

if __name__ == "__main__":
    unittest.main()
