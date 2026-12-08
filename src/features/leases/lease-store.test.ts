import { toast } from "sonner";
import { describe, expect, it, vi } from "vitest";

const { leaseGrant } = vi.hoisted(() => ({ leaseGrant: vi.fn() }));

vi.mock("@/commands/lease", () => ({
	leaseGrant,
	leaseKeepalive: vi.fn(),
	leaseList: vi.fn(),
	leaseRevoke: vi.fn(),
	leaseTimeToLive: vi.fn(),
}));

import { useLeaseStore } from "./lease-store";

describe("lease-store grantLease", () => {
	it("rejects a non-numeric TTL without calling the backend", async () => {
		useLeaseStore.setState({ grantTtl: "abc" });

		await useLeaseStore.getState().grantLease("conn-1");

		expect(toast.error).toHaveBeenCalledWith("Invalid TTL value");
		expect(leaseGrant).not.toHaveBeenCalled();
	});
});
