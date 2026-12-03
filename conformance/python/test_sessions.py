"""Sessions, events, the stream and resources through the SDK."""

import io
import os
import threading
import time
import uuid

import anthropic
import pytest


def name(prefix: str) -> str:
    return f"{prefix}-{uuid.uuid4().hex[:8]}"


def user_events(page) -> list[str]:
    # A user.message starts a turn whose status and span events interleave
    # with the client's by processed_at, as soon as the loop takes it.
    return [e.type for e in page.data if e.type.startswith("user.")]


@pytest.fixture
def setup(client: anthropic.Anthropic):
    agent = client.beta.agents.create(name=name("sdk-sess-agent"), model="claude-sonnet-5-5")
    env = client.beta.environments.create(name=name("sdk-sess-env"))
    return agent, env


def test_the_stream_names_every_event_and_ends_with_session_deleted(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    seen: list[str] = []

    def read() -> None:
        for event in client.beta.sessions.events.stream(session.id):
            seen.append(event.type)

    reader = threading.Thread(target=read)
    reader.start()
    time.sleep(0.5)
    client.beta.sessions.events.send(session.id, events=[{"type": "user.message", "content": [{"type": "text", "text": "hi"}]}])
    # The agent answers; the session can be deleted once it is idle again.
    for _ in range(100):
        if "session.status_idle" in seen:
            break
        time.sleep(0.1)
    client.beta.sessions.delete(session.id)
    reader.join(timeout=10)
    assert not reader.is_alive()
    assert seen[0] == "user.message" and seen[-1] == "session.deleted"
    assert "session.status_running" in seen and "session.status_idle" in seen


def test_create_takes_budget_initial_events_and_overrides(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(
        agent={"type": "agent_with_overrides", "id": agent.id, "system": "override"},
        environment_id=env.id,
        budget={"type": "limit", "max_list_cost": {"amount": "500", "currency": "USD"}},
        initial_events=[{"type": "user.message", "content": [{"type": "text", "text": "start"}]}],
    )
    assert session.status == "running"
    assert session.agent.system == "override"
    assert session.budget.max_list_cost.amount == "500"
    assert user_events(client.beta.sessions.events.list(session.id)) == ["user.message"]


def test_a_create_with_initial_events_streams_its_turn_to_idle(client) -> None:
    agent = client.beta.agents.create(name=name("sdk-sess-run"), model=os.environ.get("AGENTD_TEST_MODEL", "claude-sonnet-5-5"))
    env = client.beta.environments.create(name=name("sdk-sess-env"))
    session = client.beta.sessions.create(
        agent=agent.id, environment_id=env.id,
        initial_events=[{"type": "user.message", "content": [{"type": "text", "text": "Reply with the single word pong."}]}],
    )
    assert session.status == "running"
    # The stream carries only events after it opens; the turn may have started,
    # so the history is listed once the stream is open and the stream adds the rest.
    stream = client.beta.sessions.events.stream(session.id)
    seen = {e.id: e for e in client.beta.sessions.events.list(session.id, limit=1000)}

    def idle() -> bool:
        return any(e.type == "session.status_idle" for e in seen.values())

    def tail() -> None:
        for event in stream:
            seen.setdefault(event.id, event)
            if event.type == "session.status_idle":
                return

    if not idle():
        reader = threading.Thread(target=tail, daemon=True)
        reader.start()
        reader.join(timeout=120)
    stream.close()
    events = list(seen.values())
    types = [e.type for e in events]
    assert "session.status_idle" in types, f"the turn did not end within 120 s: {types}"
    assert types.count("user.message") == 1 and "session.status_running" in types and "agent.message" in types
    assert [e for e in events if e.type == "session.status_idle"][-1].stop_reason.type == "end_turn"


def test_update_merges_metadata_and_clears_on_null(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(
        agent=agent.id, environment_id=env.id, title="t", metadata={"a": "1", "b": "2"},
        budget={"type": "limit", "max_list_cost": {"amount": "1", "currency": "USD"}},
    )
    updated = client.beta.sessions.update(session.id, metadata={"a": None}, title=None, budget=None)
    assert (updated.metadata, updated.title, updated.budget) == ({"b": "2"}, None, None)


def limit(minor_units: str) -> dict:
    return {"type": "limit", "max_list_cost": {"amount": minor_units, "currency": "USD"}}


def rejection(call) -> tuple[int, str]:
    with pytest.raises(anthropic.APIStatusError) as e:
        call()
    return e.value.status_code, e.value.body["error"].get("reason")


def test_a_budget_is_set_at_create_raised_above_the_cost_and_never_re_added(client, setup) -> None:
    agent, env = setup
    with pytest.raises(anthropic.BadRequestError, match="minor units"):
        client.beta.sessions.create(agent=agent.id, environment_id=env.id, budget=limit("5.00"))
    capped = client.beta.sessions.create(agent=agent.id, environment_id=env.id, budget=limit("100"))
    assert capped.usage.list_cost is None
    assert rejection(lambda: client.beta.sessions.update(capped.id, budget=limit("0"))) == (400, "budget_not_raised")
    assert client.beta.sessions.update(capped.id, budget=limit("50")).budget.max_list_cost.amount == "50"
    client.beta.sessions.update(capped.id, budget=None)
    assert rejection(lambda: client.beta.sessions.update(capped.id, budget=limit("50"))) == (400, "budget_create_only")
    uncapped = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    assert rejection(lambda: client.beta.sessions.update(uncapped.id, budget=limit("50"))) == (400, "budget_create_only")


def test_the_list_filters_by_status_and_hides_archived(client, setup) -> None:
    agent, env = setup
    a = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    b = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    client.beta.sessions.archive(b.id)
    ids = [s.id for s in client.beta.sessions.list(agent_id=agent.id, statuses=["idle"])]
    assert ids == [a.id]
    with_archived = [s.id for s in client.beta.sessions.list(agent_id=agent.id, include_archived=True, order="asc")]
    assert with_archived == [a.id, b.id]


def test_events_take_the_runner_limit_and_filters(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    client.beta.sessions.events.send(session.id, events=[
        {"type": "user.message", "content": [{"type": "text", "text": "a"}]},
        {"type": "user.interrupt"},
    ])
    page = client.beta.sessions.events.list(session.id, limit=1000, types=["user.interrupt"])
    assert [e.type for e in page.data] == ["user.interrupt"]
    newest = client.beta.sessions.events.list(session.id, order="desc")
    assert user_events(newest) == ["user.interrupt", "user.message"]


def test_tool_results_and_rich_content_are_accepted(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    sent = client.beta.sessions.events.send(session.id, events=[
        {"type": "user.tool_result", "tool_use_id": "sevt_011CZZZZZZZZZZZZZZZZZZZZ", "content": [{"type": "text", "text": "ok"}]},
        {"type": "user.custom_tool_result", "custom_tool_use_id": "sevt_011CZZZZZZZZZZZZZZZZZZZZ"},
        {"type": "user.message", "content": [
            {"type": "image", "source": {"type": "url", "url": "https://example.com/a.png"}},
            {"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": "d"}},
        ]},
    ])
    assert [e.type for e in sent.data] == ["user.tool_result", "user.custom_tool_result", "user.message"]


def test_resources_can_be_added_listed_and_deleted(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    file = client.beta.files.upload(file=("r.txt", io.BytesIO(b"r"), "text/plain"))
    resource = client.beta.sessions.resources.add(session.id, type="file", file_id=file.id)
    assert resource.file_id == file.id and resource.created_at is not None
    assert [r.id for r in client.beta.sessions.resources.list(session.id)] == [resource.id]
    assert client.beta.sessions.resources.retrieve(resource.id, session_id=session.id).id == resource.id
    deleted = client.beta.sessions.resources.delete(resource.id, session_id=session.id)
    assert (deleted.id, deleted.type) == (resource.id, "session_resource_deleted")


def test_an_unknown_thread_is_not_found(client, setup) -> None:
    agent, env = setup
    session = client.beta.sessions.create(agent=agent.id, environment_id=env.id)
    assert list(client.beta.sessions.threads.list(session.id)) == []
    with pytest.raises(anthropic.NotFoundError):
        client.beta.sessions.threads.retrieve("sthr_011CZZZZZZZZZZZZZZZZZZZZ", session_id=session.id)


def test_invalid_initial_events_create_no_session(client, setup) -> None:
    agent, env = setup
    with pytest.raises(anthropic.BadRequestError):
        client.beta.sessions.create(agent=agent.id, environment_id=env.id, initial_events=[
            {"type": "user.define_outcome", "description": "d", "rubric": {"type": "text", "content": "r"}, "max_iterations": 99},
        ])
    assert list(client.beta.sessions.list(agent_id=agent.id)) == []
    with pytest.raises(anthropic.BadRequestError):
        client.beta.sessions.create(agent={"type": "agent_with_overrides", "id": agent.id, "model": "not-a-model"}, environment_id=env.id)
