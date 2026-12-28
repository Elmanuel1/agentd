"""The triggers and the kinds of change, as rules.toml has them for this repository."""
import unittest
from pathlib import Path

import ai_checks
import checks

CODE = "crates/engine/src/turn.rs"
MIGRATION = "crates/adapters/store-postgres/migrations/V99__a.sql"
PLAN = ".specs/a/requirements.md"
DOCUMENT = {"pr-body"}
BASE = DOCUMENT | {"design", "security", "review"}
BUILT = BASE | {"test"}
# Every trigger in rules.toml, each with a change that sets it off.
EXAMPLES = [
    ("a description a reader can follow", "docs/a.md", "x"),
    ("the plan the work will follow", PLAN, "x"),
    ("a plan for who can see or change data", PLAN, "x"),
    ("a second look at the plan by someone who did not write it", PLAN, "x"),
    ("agreeing the approach before building it", CODE, "x"),
    ("keeping out anyone who should not see or change data", CODE, "x"),
    ("a second look by someone who did not write it", CODE, "x"),
    ("proof that each new behaviour works", CODE, "x"),
    ("a change to the database's tables", MIGRATION, "x"),
    ("a new or changed endpoint", "crates/resources/files/src/routes.rs", '        .route("/things", get(list))'),
    ("who may call the API", "crates/api/src/edge/auth.rs", "x"),
    ("what a caller, a tool or agentd itself may reach", "crates/shared/src/net.rs", "x"),
    ("how a secret is stored", "crates/resources/vaults/src/lib.rs", "x"),
    ("a new outside call", CODE, "    let http = reqwest::Client::builder()"),
    ("cloud permissions", "deploy/iam/a-policy.json", "x"),
    ("what a pod may reach or act as", "deploy/helm/agentd/templates/networkpolicy.yaml", "x"),
    ("CI permissions", ".github/workflows/a.yml", "  id-token: write", "-"),
    ("a secret or token in CI", ".github/workflows/a.yml", "x: ${{ secrets.X }}"),
    ("an action CI runs", ".github/workflows/a.yml", "uses: a/b@1"),
    ("a dependency or base image", "crates/engine/Cargo.toml", "x"),
]


def changed(name, line="x", sign="+"):
    return {"filename": name, "status": "modified", "patch": f"{sign}{line}"}


def reasons(*change):
    return ai_checks.triggered(*ai_checks.load_rules(), [changed(*change)])


class Triggers(unittest.TestCase):

    def test_each_example_sets_off_its_trigger(self):
        for why, *change in EXAMPLES:
            with self.subTest(why=why):
                self.assertIn(why, [rule.why for rules in reasons(*change).values() for rule in rules])

    def test_every_trigger_has_an_example(self):
        self.assertEqual({rule.why for rule in ai_checks.load_rules()[1]}, {why for why, *_ in EXAMPLES})

    def test_each_change_calls_for_its_skills(self):
        for name, line, expected in [
            (CODE, "x", BUILT),
            ("crates/engine/src/turn/delegation/create_agent.md", "x", BUILT),
            (MIGRATION, "x", BUILT | {"build"}),
            ("scripts/ai-checks/rules.py", "x", BUILT),
            ("docker/postgres/start-tls.sh", "x", BUILT),
            ("docker/webhook-receiver/receiver.py", "x", BUILT),
            ("Cargo.lock", "x", BASE),
            ("deploy/helm/agentd/values.yaml", "x", BASE),
            ("docker/Dockerfile", "x", BASE),
            (".github/workflows/ci.yml", "x", BASE),
            (PLAN, "x", BASE),
            ("docs/a.md", "x", DOCUMENT),
            ("README.md", "x", DOCUMENT),
            ("deploy/iam/README.md", "x", DOCUMENT),
            ("scripts/README.md", "x", DOCUMENT),
            ("crates/api/src/README.md", "x", DOCUMENT),
        ]:
            with self.subTest(name=name, line=line):
                self.assertEqual(expected, set(reasons(name, line)))

    def test_a_test_is_reviewed_and_needs_no_tests_of_its_own(self):
        for name in ["crates/api/tests/edge.rs", "crates/api/src/edge/reach/tests.rs", "crates/api/src/config/tests/keys.rs", "crates/api/src/telemetry/redaction_tests.rs",
                     "crates/test-support/src/lib.rs", "conformance/python/test_edge.py", "conformance/typescript/client.mjs", "scripts/ai-checks/test_page.py", "perf/agentd.js"]:
            with self.subTest(name=name):
                self.assertEqual(BASE, set(reasons(name, "    tokio::spawn(async move {")))

    def test_outside_calls_are_found_as_this_repository_writes_them(self):
        for line in ("    let s3 = aws_sdk_s3::Client::from_conf(conf.build());", "    let client = redis::Client::open(url)?;", "    let builder = ClusterClientBuilder::new([url]);",
                     "    Node::Single(Box::new(Client::build_with_tls(url, certs)?))", "    let mut config = ClientConfig::new();", "    let r = self.http.post(url).send().await?;",
                     "    let c = Connection::connect(options).await?;"):
            with self.subTest(line=line):
                self.assertIn("a new outside call", [rule.why for rule in reasons(CODE, line)["security"]])

    def test_what_signs_or_stores_a_credential_says_so(self):
        for name, why in [("crates/resources/work/src/tokens.rs", "who may call the API"), ("crates/adapters/store-postgres/src/entities/vault_credentials/write.rs", "how a secret is stored")]:
            with self.subTest(name=name):
                self.assertIn(why, [rule.why for rule in reasons(name)["security"]])

    def test_a_local_action_is_not_one_from_outside(self):
        self.assertNotIn("an action CI runs", [rule.why for rule in reasons(".github/workflows/a.yml", "uses: ./.github/actions/a")["security"]])

    def test_every_review_must_end_in_a_round_that_passed(self):
        self.assertEqual([], [rule.why for rule in ai_checks.load_rules()[1] if rule.skill == "review" and not rule.rounds])


class Kinds(unittest.TestCase):

    def setUp(self):
        self.config, _ = ai_checks.load_rules()

    def test_each_file_belongs_to_its_kind_of_change(self):
        for kind, names in {
            "only a spec": [PLAN, ".specs/a/adr/0001-x.md"],
            "only a feature": [CODE, MIGRATION, "crates/engine/src/turn/delegation/create_agent.md", "Cargo.toml", "docker/Dockerfile", "deploy/helm/agentd/values.yaml", ".github/workflows/ci.yml", "scripts/a.py"],
            "no spec and no feature": ["docs/a.md", "README.md", "deploy/iam/README.md", "crates/api/tests/edge.rs", "conformance/README.md"],
        }.items():
            for name in names:
                with self.subTest(name=name):
                    self.assertEqual(kind, checks.judge_checks(self.config, [changed(name)], "", False, Path("/nowhere"))[0].detail)

    def test_a_migration_goes_with_its_code_and_a_spec_does_not(self):
        for names, verdict in [((MIGRATION, CODE), "OK"), ((PLAN, CODE), "MISSING"), ((PLAN, MIGRATION), "MISSING"), ((PLAN, "docs/a.md"), "OK")]:
            with self.subTest(names=names):
                self.assertEqual(verdict, checks.judge_checks(self.config, [changed(name) for name in names], "", False, Path("/nowhere"))[0].verdict)

    def test_every_kind_has_its_checks_and_all_but_a_plan_meet_a_requirement(self):
        self.assertEqual(set(self.config["kinds"]) | {"all"}, set(self.config["checks"]))
        self.assertEqual(set(self.config["kinds"]) - {"a spec"}, set(self.config["requirements"]))
        for kind, names in self.config["checks"].items():
            with self.subTest(kind=kind):
                self.assertEqual(set(), set(names) - set(self.config["checks"]["all"]))

    def test_only_a_high_stakes_skip_asks_the_user(self):
        for path, skill, expected in [(CODE, "design", "REVIEW"), (CODE, "security", "ASK"), (CODE, "review", "ASK"), ("docs/a.md", "pr-body", "ASK"), (MIGRATION, "design", "ASK"),
                                      ("crates/api/src/edge/auth.rs", "design", "ASK"), ("crates/shared/src/hash.rs", "design", "ASK"), ("crates/api/src/session_grants.rs", "design", "ASK"), ("crates/resources/webhooks/src/endpoints/service.rs", "design", "ASK"), ("crates/resources/webhooks/src/endpoints.rs", "design", "ASK"), ("crates/resources/api-keys/src/lib.rs", "design", "ASK"), *[(f"crates/adapters/store-postgres/src/entities/{name}.rs", "design", "ASK") for name in ("vault_secrets", "vault_secrets/cipher", "api_keys", "admin_keys", "vault_credentials", "vault_credentials/write", "vaults", "vaults/archive", "vaults/secret", "webhook_endpoints/secrets", "webhook_endpoints")],
                                      *((f"crates/{path}", "design", "ASK") for path in ("resources/work/src/caller.rs", "resources/files/src/session.rs", "engine/src/turn/policy.rs", "shared/src/tenancy.rs", "shared/src/net.rs", "shared/src/net/refused.rs",
                                                                                     "engine/src/turn/policy/mcp.rs", "engine/src/mcp/servers/reach.rs", "resources/environments/src/networking.rs", "resources/sessions/src/service/egress.rs", "resources/work/src/proxy.rs", "adapters/store-postgres/src/tls.rs")),
                                      ("deploy/helm/agentd/templates/networkpolicy.yaml", "design", "ASK"), ("deploy/helm/agentd/templates/serviceaccounts.yaml", "design", "ASK"),
                                      ("crates/resources/work/src/secret.rs", "design", "ASK"), ("crates/adapters/store-postgres/src/schema/vault_secrets_table.rs", "design", "ASK"), ("crates/resources/vaults/src/lib.rs", "design", "ASK"), ("crates/resources/work/src/tokens.rs", "design", "ASK"), ("crates/adapters/aws-common/src/iam.rs", "design", "ASK"), ("crates/resources/webhooks/src/sign.rs", "design", "ASK"), ("deploy/iam/a-policy.json", "design", "ASK"), ("crates/resources/agents/src/lib.rs", "design", "REVIEW")]:
            with self.subTest(path=path, skill=skill):
                body = f"## Skills\n{ai_checks.TEMPLATE}\n| {skill} | w | Not used: a renamed label |\n\n{reviewed([skill])}"
                _, findings = ai_checks.check(*ai_checks.load_rules(), body, [changed(path)])
                self.assertEqual([expected], [finding.verdict for finding in findings if finding.skill == skill])


def reviewed(skills, entries=()):
    def rows(names):
        return "".join(f"| {name} | PASS | Every case was run and the result was right. |\n" for name in names)
    return ("## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n| 1 | a1b2c3d | PASS | 0 | 0 |\n\n"
            f"| Skill | Verdict | Why |\n|---|---|---|\n{rows(skills)}\n| Entry | Verdict | Why |\n|---|---|---|\n{rows(entries)}\n")


def description(kind, skills, entries=()):
    config, _ = ai_checks.load_rules()
    used = "".join(f"| {skill} | w | Used: {'1 round, PASS' if skill == 'review' else 'the agreed plan'} |\n" for skill in sorted(skills))
    results = "".join(f"| {name} | {'PASS' if name in config['checks'][kind] else 'not applicable'} | nothing found |\n" for name in config["checks"]["all"])
    return f"## Skills\n{ai_checks.TEMPLATE}\n{used}\n{reviewed(sorted(skills - {'review'}), entries)}| Check | Result | Detail |\n|---|---|---|\n{results}\n"


if __name__ == "__main__":
    unittest.main()
