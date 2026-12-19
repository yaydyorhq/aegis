import { createBrowserRouter, Navigate } from "react-router-dom";
import { AppShell, useShell } from "./components/layout/AppShell";
import { DashboardPage } from "./pages/Dashboard";
import { useAppStore } from "./store/app";

function Shell() {
  const profileName = useAppStore((s) => s.profileName);
  return <AppShell profileName={profileName} />;
}

function DashboardRoute() {
  const { openQuickTask } = useShell();
  return <DashboardPage onQuickTask={openQuickTask} />;
}

export const router = createBrowserRouter([
  {
    element: <Shell />,
    children: [
      { path: "/", element: <DashboardRoute /> },
      { path: "/activity", lazy: async () => ({ Component: (await import("./pages/Activity")).ActivityPage }) },
      { path: "/wallets", lazy: async () => ({ Component: (await import("./pages/Wallets")).WalletsPage }) },
      { path: "/minting", lazy: async () => ({ Component: (await import("./pages/Minting")).MintingPage }) },
      { path: "/eligible", lazy: async () => ({ Component: (await import("./pages/EligibleCheck")).EligibleCheckPage }) },
      { path: "/nft-checker", lazy: async () => ({ Component: (await import("./pages/NftChecker")).NftCheckerPage }) },
      { path: "/gallery", lazy: async () => ({ Component: (await import("./pages/Gallery")).GalleryPage }) },
      { path: "/transfer", lazy: async () => ({ Component: (await import("./pages/Transfer")).TransferPage }) },
      { path: "/bulk-sell", lazy: async () => ({ Component: (await import("./pages/BulkSell")).BulkSellPage }) },
      { path: "/instant-sell", lazy: async () => ({ Component: (await import("./pages/InstantSell")).InstantSellPage }) },
      { path: "/swap", lazy: async () => ({ Component: (await import("./pages/Swap")).SwapPage }) },
      { path: "/pnl", lazy: async () => ({ Component: (await import("./pages/Pnl")).PnlPage }) },
      { path: "/chains", lazy: async () => ({ Component: (await import("./pages/ChainsRpc")).ChainsRpcPage }) },
      { path: "/api-settings", lazy: async () => ({ Component: (await import("./pages/ApiSettings")).ApiSettingsPage }) },
      { path: "/settings", lazy: async () => ({ Component: (await import("./pages/Settings")).SettingsPage }) },
      { path: "*", element: <Navigate to="/" replace /> },
    ],
  },
]);
