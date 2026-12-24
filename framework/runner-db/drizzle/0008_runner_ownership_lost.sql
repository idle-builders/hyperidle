ALTER TABLE agent_session_requests
    DROP CONSTRAINT agent_session_requests_termination_reason_ck,
    ADD CONSTRAINT agent_session_requests_termination_reason_ck CHECK (
        termination_reason IN ('user_done', 'user_crashed', 'handoff', 'shutdown', 'ownership_lost')
    );
