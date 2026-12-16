-- Migration 0006: drop every agent_session_requests row whose source_kind was 'subscription'.
-- The kind no longer exists: a pending or claimed row would be picked up again after its lease
-- and refused, so none may stay, whatever its status. No table references these rows.
DELETE FROM "agent_session_requests" WHERE "source_kind" = 'subscription';
