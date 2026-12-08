import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { EtcdKey } from "@/commands/types";
import { ExportDialog } from "./ExportDialog";
import { useKeysStore } from "./keys-store";

const exportKeys = vi.fn().mockResolvedValue(undefined);
const key = (name: string): EtcdKey => ({
	key: name,
	value: "v",
	version: 1,
	create_revision: 1,
	mod_revision: 1,
	lease: 0,
});

describe("ExportDialog", () => {
	beforeEach(() => {
		exportKeys.mockClear();
		useKeysStore.setState({
			showExportDialog: true,
			keys: [key("a"), key("b")],
			selectedKeysForExport: new Set(["a"]),
			exportKeys,
		});
	});

	it("exports only the selected keys", () => {
		render(<ExportDialog connectionId="conn-1" />);
		fireEvent.click(
			screen.getByRole("button", { name: /Export Selected \(1\)/ }),
		);
		expect(exportKeys).toHaveBeenCalledWith("conn-1", true);
	});

	it("exports every key", () => {
		render(<ExportDialog connectionId="conn-1" />);
		fireEvent.click(screen.getByRole("button", { name: /Export All \(2\)/ }));
		expect(exportKeys).toHaveBeenCalledWith("conn-1", false);
	});
});
