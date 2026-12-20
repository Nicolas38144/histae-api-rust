import copy
import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "scripts/openapi-contract.py"
SPEC = importlib.util.spec_from_file_location("openapi_contract", SCRIPT)
CONTRACT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CONTRACT)


class CompatibilityTest(unittest.TestCase):
    def setUp(self):
        self.original = CONTRACT.generate()
        self.changed = copy.deepcopy(self.original)

    def rejected(self):
        with self.assertRaises(AssertionError):
            CONTRACT.check_previous(self.original, self.changed)

    def test_removed_operation(self):
        del self.changed["paths"]["/api/users/me/profile/bio"]["patch"]
        self.rejected()

    def test_withdrawal_204_removed(self):
        del self.changed["paths"]["/api/users/me/consents"]["put"]["responses"]["204"]
        self.rejected()

    def test_changed_enum(self):
        self.changed["components"]["schemas"]["InitialSexWrite"]["properties"]["sex"]["enum"].remove("other")
        self.rejected()

    def test_new_required_input(self):
        schema = self.changed["components"]["schemas"]["BiographyWrite"]
        schema["properties"]["firstname"] = {"type":"string"}
        schema["required"].append("firstname")
        self.rejected()

    def test_field_renamed(self):
        properties = self.changed["components"]["schemas"]["Profile"]["properties"]
        properties["locked"] = properties.pop("sex_locked")
        self.rejected()

    def test_type_changed(self):
        self.changed["components"]["schemas"]["Profile"]["properties"]["sex_locked"] = {"type":"string"}
        self.rejected()

    def test_pagination_changed(self):
        parameters = self.changed["paths"]["/api/feed"]["get"]["parameters"]
        next(p for p in parameters if p["name"] == "cursor")["schema"] = {"type":"integer"}
        self.rejected()

    def test_removed_sse_event(self):
        del self.changed["paths"]["/api/users/me/events"]["get"]["x-sse-events"]["message.read"]
        self.rejected()

    def test_compatible_optional_field(self):
        self.changed["components"]["schemas"]["Profile"]["properties"]["new_optional"] = {"type":"string"}
        CONTRACT.check_previous(self.original, self.changed)

    def test_fixtures(self):
        CONTRACT.check_fixtures(self.original)


if __name__ == "__main__":
    unittest.main()
