"""User profiles through the SDK, and the session one is named on."""

import uuid

import anthropic
import pytest


def test_a_profile_is_made_changed_listed_and_deleted(client: anthropic.Anthropic) -> None:
    reference = uuid.uuid4().hex
    made = client.user_profiles.create(name="Ada", external_user_details={"reference_id": reference})
    assert made.id.startswith("uprof_")
    assert (made.type, made.access_type, made.enforcement_status) == ("user_profile", "application", "unrestricted")
    assert made.external_user_details.reference_id == reference

    changed = client.user_profiles.update(made.id, metadata={"plan": "pro"})
    assert (changed.name, changed.metadata) == ("Ada", {"plan": "pro"})
    assert client.user_profiles.retrieve(made.id) == changed
    assert made.id in [profile.id for profile in client.user_profiles.list(limit=5)]

    deleted = client.user_profiles.delete(made.id)
    assert (deleted.id, deleted.type) == (made.id, "user_profile_deleted")
    with pytest.raises(anthropic.NotFoundError):
        client.user_profiles.retrieve(made.id)


def test_a_session_keeps_the_profile_its_header_names(client: anthropic.Anthropic) -> None:
    agent = client.beta.agents.create(name=f"sdk-prof-{uuid.uuid4().hex[:8]}", model="claude-sonnet-5-5")
    env = client.beta.environments.create(name=f"sdk-prof-{uuid.uuid4().hex[:8]}")
    profile = client.user_profiles.create()

    def start(user_profile: str):
        headers = {"anthropic-user-profile-id": user_profile}
        return client.beta.sessions.create(agent=agent.id, environment_id=env.id, extra_headers=headers)

    session = start(profile.id)
    assert client.beta.sessions.retrieve(session.id).to_dict()["user_profile_id"] == profile.id
    with pytest.raises(anthropic.BadRequestError):
        start("uprof_unknown")
