import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { BulkDeleteDialog } from "./BulkDeleteDialog";
import { useKeysStore } from "./keys-store";

describe("BulkDeleteDialog", () => {
	it("deletes the selected keys on confirm", () => {
		const deleteSelectedKeys = vi.fn().mockResolvedValue(undefined);
		useKeysStore.setState({
			showBulkDeleteDialog: true,
			selectedKeys: new Set(["a", "b"]),
			isBulkOperationInProgress: false,
			deleteSelectedKeys,
		});

		render(<BulkDeleteDialog connectionId="conn-1" />);
		fireEvent.click(screen.getByRole("button", { name: /Delete 2 Keys/ }));

		expect(deleteSelectedKeys).toHaveBeenCalledWith("conn-1");
	});
});
