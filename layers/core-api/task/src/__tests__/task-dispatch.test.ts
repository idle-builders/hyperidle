import { expect, test } from "vitest";
import { decideTaskDispatch } from "../task-dispatch.js";

const pickup = {
	prevState: undefined,
	prevOwnerAgentId: undefined,
	resolvedState: "accepted",
	nextOwnerAgentId: "a",
	explicitOwnerAgentId: undefined,
};
test.each([
	{ prevState: undefined, occasion: "accepted" },
	{ prevState: "proposed", occasion: "accepted" },
	{ prevState: "hold", occasion: "retry" },
])("picks up from $prevState with the resolved owner", ({ prevState, occasion }) => {
	expect(decideTaskDispatch({ ...pickup, prevState })).toEqual({ occasion, ownerAgentId: "a" });
});

test.each(["accepted", "in_progress"])(
	"handoff depends on the previous %s state even when leaving it",
	(prevState) => {
		expect(
			decideTaskDispatch({
				...pickup,
				prevState,
				prevOwnerAgentId: "a",
				resolvedState: "review",
				nextOwnerAgentId: "run-id",
				explicitOwnerAgentId: "run-id",
			}),
		).toEqual({ occasion: "owner_handoff", ownerAgentId: "run-id" });
	},
);

test.each([
	{ prevState: "accepted" },
	{ prevState: "in_progress", resolvedState: "in_progress" },
	{ prevState: "accepted", explicitOwnerAgentId: "a", prevOwnerAgentId: "a" },
	{ prevState: "in_progress", nextOwnerAgentId: null, explicitOwnerAgentId: null },
	{ nextOwnerAgentId: null },
	{ resolvedState: "proposed", explicitOwnerAgentId: "a" },
])("does not dispatch %o", (changes) => {
	expect(decideTaskDispatch({ ...pickup, ...changes })).toBeNull();
});
