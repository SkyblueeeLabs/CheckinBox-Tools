import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import TransferDialog from "../TransferDialog";
import { api } from "../../lib/api";

vi.mock("../../lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/api")>();
  return {
    ...actual,
    api: {
      pickTransferSavePath: vi.fn(),
      exportAccounts: vi.fn(),
      pickTransferFile: vi.fn(),
      previewAccountsImport: vi.fn(),
      importAccounts: vi.fn(),
    },
  };
});

beforeEach(() => {
  HTMLDialogElement.prototype.showModal = vi.fn(function (this: HTMLDialogElement) {
    this.setAttribute("open", "");
  });
  vi.mocked(api.pickTransferSavePath).mockResolvedValue("C:/Downloads/cockpit-accounts.json");
  vi.mocked(api.exportAccounts).mockResolvedValue({
    path: "C:/Downloads/cockpit-accounts.json",
    accounts: 3,
    encrypted: false,
    format: "cockpit",
    warnings: ["码道号（CodeArts（码道））不在 Cockpit Tools 支持范围内，未写入 cockpit 包"],
  });
  vi.mocked(api.pickTransferFile).mockResolvedValue("C:/Downloads/raw-workbuddy.json");
  vi.mocked(api.previewAccountsImport).mockResolvedValue({
    format: "raw",
    encrypted: false,
    exportedAt: null,
    entries: [],
    warnings: ["这是一个包含 1 条的裸数组（单平台导出），请在「平台」下拉中指定对应平台后再解析"],
  });
});

afterEach(() => {
  vi.clearAllMocks();
});

describe("TransferDialog（账号迁移对话框）", () => {
  it("勾选 cockpit 兼容格式时不需要填密码，确认风险即可导出并展示跳过提示", async () => {
    render(<TransferDialog mode="export" onClose={() => {}} />);

    const exportBtn = screen.getByRole("button", { name: "导出到文件" });
    expect(exportBtn).toBeDisabled();

    fireEvent.click(screen.getByLabelText(/兼容 cockpit-tools 格式/));
    expect(screen.queryByPlaceholderText(/至少 6 位/)).not.toBeInTheDocument();
    expect(screen.getByText(/设置 → 数据管理 → 数据导入/)).toBeInTheDocument();
    expect(exportBtn).toBeDisabled();

    fireEvent.click(screen.getByLabelText(/我知道这是明文文件/));
    expect(exportBtn).not.toBeDisabled();

    fireEvent.click(exportBtn);
    await waitFor(() =>
      expect(api.exportAccounts).toHaveBeenCalledWith(
        "C:/Downloads/cockpit-accounts.json",
        null,
        false,
        true,
      ),
    );
    expect(await screen.findByText(/不在 Cockpit Tools 支持范围内/)).toBeInTheDocument();
  });

  it("导入页不渲染原始星号，切换平台下拉后自动重新解析预览", async () => {
    render(<TransferDialog mode="import" onClose={() => {}} />);

    expect(screen.queryByText(/\*\*不需要密码\*\*/)).not.toBeInTheDocument();
    expect(screen.getByText("不需要密码")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "选择…" }));
    await waitFor(() =>
      expect(api.previewAccountsImport).toHaveBeenCalledWith(
        "C:/Downloads/raw-workbuddy.json",
        null,
        null,
      ),
    );

    vi.mocked(api.previewAccountsImport).mockResolvedValueOnce({
      format: "raw",
      encrypted: false,
      exportedAt: null,
      entries: [
        {
          provider: "workbuddy",
          providerName: "WorkBuddy",
          label: "WB用户",
          portable: true,
          requiresReauth: false,
          exists: false,
          note: null,
          hasToken: true,
          expiresAtMs: 0,
          expired: false,
        },
      ],
      warnings: [],
    });

    fireEvent.change(screen.getByLabelText("平台"), { target: { value: "workbuddy" } });
    await waitFor(() =>
      expect(api.previewAccountsImport).toHaveBeenLastCalledWith(
        "C:/Downloads/raw-workbuddy.json",
        null,
        "workbuddy",
      ),
    );
    expect(await screen.findByText("WB用户")).toBeInTheDocument();
  });
});
