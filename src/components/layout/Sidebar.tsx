import { useEffect, useState } from "react";
import { NavLink, useLocation } from "react-router-dom";
import {
  LayoutDashboard,
  Activity,
  Wallet,
  Flame,
  BadgeCheck,
  Image,
  GalleryVerticalEnd,
  Send,
  Tag,
  Zap,
  ArrowDownUp,
  ChartNoAxesCombined,
  Network,
  KeyRound,
  Settings,
  ChevronRight,
  CreditCard,
  CalendarDays,
  Infinity as InfinityIcon,
  Sun,
  Moon,
  type LucideIcon,
} from "lucide-react";
import { cn } from "../../lib/utils";
import { StatusDot } from "../ui";
import { LogoMark } from "../LogoMark";
import { useAppStore, useVaultStore } from "../../store/app";

interface NavLeaf {
  to: string;
  label: string;
  icon: LucideIcon;
  end?: boolean;
}

interface NavBranch {
  key: string;
  label: string;
  icon: LucideIcon;
  matchPaths: string[];
  children: NavLeaf[];
}

type NavEntry = NavLeaf | NavBranch;

const groups: { title: string; items: NavEntry[] }[] = [
  {
    title: "Overview",
    items: [
      { to: "/", label: "Dashboard", icon: LayoutDashboard, end: true },
      { to: "/activity", label: "Activity", icon: Activity },
    ],
  },
  {
    title: "Platform",
    items: [
      {
        key: "mint-group",
        label: "Mint",
        icon: Flame,
        matchPaths: ["/minting", "/eligible"],
        children: [
          { to: "/minting", label: "Tasks", icon: Flame },
          { to: "/eligible", label: "Eligibility", icon: BadgeCheck },
        ],
      },
      {
        key: "pnl-group",
        label: "PnL",
        icon: ChartNoAxesCombined,
        matchPaths: ["/pnl"],
        children: [
          { to: "/pnl?tab=card", label: "PnL Card", icon: CreditCard },
          { to: "/pnl?tab=monthly", label: "Monthly PnL", icon: CalendarDays },
          { to: "/pnl?tab=lifetime", label: "Lifetime PnL", icon: InfinityIcon },
          {
            to: "/pnl?tab=collection",
            label: "Collection Scan",
            icon: ChartNoAxesCombined,
          },
        ],
      },
      { to: "/gallery", label: "Portfolio / Gallery", icon: Image },
      { to: "/nft-checker", label: "NFT Checker", icon: GalleryVerticalEnd },
      { to: "/bulk-sell", label: "Bulk Sell", icon: Tag },
      { to: "/instant-sell", label: "Instant Sell", icon: Zap },
      { to: "/transfer", label: "Transfer", icon: Send },
      { to: "/swap", label: "Swap", icon: ArrowDownUp },
      { to: "/wallets", label: "Wallet Profiles", icon: Wallet },
    ],
  },
  {
    title: "Infrastructure",
    items: [
      { to: "/chains", label: "Chains & RPC", icon: Network },
      { to: "/api-settings", label: "API Settings", icon: KeyRound },
      { to: "/settings", label: "Settings", icon: Settings },
    ],
  },
];

export function Sidebar({
  profileName,
  collapsed = false,
}: {
  profileName: string;
  collapsed?: boolean;
}) {
  const { pathname, search } = useLocation();
  const fullUrl = `${pathname}${search}`;
  const unlocked = useVaultStore((s) => s.status?.unlocked ?? false);
  const theme = useAppStore((s) => s.theme);
  const setTheme = useAppStore((s) => s.setTheme);

  const [openBranches, setOpenBranches] = useState<Record<string, boolean>>({
    "mint-group": true,
    "pnl-group": true,
  });

  const [clock, setClock] = useState(() =>
    new Date().toLocaleTimeString("en-GB", { hour12: false }),
  );

  useEffect(() => {
    const t = setInterval(
      () => setClock(new Date().toLocaleTimeString("en-GB", { hour12: false })),
      1000,
    );
    return () => clearInterval(t);
  }, []);

  const isDark =
    theme === "dark" ||
    (theme === "system" &&
      !document.documentElement.classList.contains("light"));

  function toggleTheme() {
    setTheme(isDark ? "light" : "dark");
  }

  function toggleBranch(key: string) {
    setOpenBranches((prev) => ({ ...prev, [key]: !prev[key] }));
  }

  function isLeafActive(to: string, end?: boolean): boolean {
    if (to.includes("?")) {
      return fullUrl === to || (pathname === "/pnl" && !search && to.endsWith("tab=collection"));
    }
    return end ? pathname === to : pathname.startsWith(to);
  }

  return (
    <aside
      className={cn(
        "flex h-full shrink-0 flex-col border-r border-line bg-panel transition-[width] duration-200 ease-out",
        collapsed ? "w-[60px]" : "w-60",
      )}
    >
      <div
        className={cn(
          "flex h-[52px] items-center border-b border-line",
          collapsed ? "justify-center px-2" : "gap-2.5 px-4",
        )}
        data-tauri-drag-region
      >
        <LogoMark className="h-7 w-7 shrink-0" />
        {!collapsed ? (
          <div className="flex flex-col leading-tight">
            <span className="font-mono text-[13px] font-semibold uppercase tracking-[0.18em] text-fg">
              Aegis
            </span>
            <span className="font-mono text-[9.5px] text-muted">
              v0.2.0 · Velox
            </span>
          </div>
        ) : null}
      </div>

      <nav className="flex-1 overflow-y-auto px-2 py-3">
        {groups.map((g) => (
          <div key={g.title} className="mb-4">
            {!collapsed ? (
              <div className="px-2.5 pb-1.5 font-mono text-[9.5px] font-semibold uppercase tracking-[0.12em] text-muted">
                {g.title}
              </div>
            ) : null}
            <div className="space-y-0.5">
              {g.items.map((item) => {
                if ("children" in item) {
                  const branchActive = item.matchPaths.some((p) =>
                    pathname.startsWith(p),
                  );
                  const isOpen = openBranches[item.key] ?? branchActive;

                  if (collapsed) {
                    const firstChild = item.children[0];
                    return (
                      <NavLink
                        key={item.key}
                        to={firstChild.to}
                        title={item.label}
                        className={cn(
                          "flex items-center justify-center rounded-lg py-2 transition-colors",
                          branchActive
                            ? "bg-accent/15 text-accent"
                            : "text-muted hover:bg-line/50 hover:text-fg",
                        )}
                      >
                        <item.icon className="h-[16px] w-[16px]" strokeWidth={1.8} />
                      </NavLink>
                    );
                  }

                  return (
                    <div key={item.key} className="space-y-0.5">
                      <button
                        type="button"
                        onClick={() => toggleBranch(item.key)}
                        className={cn(
                          "flex w-full items-center gap-2.5 rounded-lg px-2.5 py-[7px] text-[13px] font-medium transition-colors",
                          branchActive
                            ? "text-fg"
                            : "text-muted hover:bg-line/40 hover:text-fg",
                        )}
                      >
                        <item.icon
                          className={cn(
                            "h-[15px] w-[15px] shrink-0",
                            branchActive && "text-accent",
                          )}
                          strokeWidth={1.75}
                        />
                        <span className="flex-1 truncate text-left">
                          {item.label}
                        </span>
                        <ChevronRight
                          className={cn(
                            "h-3.5 w-3.5 shrink-0 text-muted transition-transform duration-200",
                            isOpen && "rotate-90",
                          )}
                        />
                      </button>
                      {isOpen ? (
                        <div className="ml-3.5 space-y-0.5 border-l border-line pl-2.5">
                          {item.children.map((child) => {
                            const active = isLeafActive(child.to, child.end);
                            return (
                              <NavLink
                                key={child.to}
                                to={child.to}
                                className={cn(
                                  "flex items-center gap-2 rounded-md px-2 py-1.5 text-[12.5px] transition-colors",
                                  active
                                    ? "bg-accent/15 font-medium text-fg"
                                    : "text-muted hover:bg-line/40 hover:text-fg",
                                )}
                              >
                                <child.icon
                                  className={cn(
                                    "h-3.5 w-3.5 shrink-0",
                                    active && "text-accent",
                                  )}
                                  strokeWidth={1.75}
                                />
                                <span className="truncate">{child.label}</span>
                              </NavLink>
                            );
                          })}
                        </div>
                      ) : null}
                    </div>
                  );
                }

                const active = isLeafActive(item.to, item.end);
                return (
                  <NavLink
                    key={item.to}
                    to={item.to}
                    end={item.end}
                    title={collapsed ? item.label : undefined}
                    className={cn(
                      "flex items-center rounded-lg text-[13px] transition-colors",
                      collapsed
                        ? "justify-center py-2"
                        : "gap-2.5 px-2.5 py-[7px]",
                      active
                        ? "bg-accent/15 font-medium text-fg"
                        : "text-muted hover:bg-line/40 hover:text-fg",
                    )}
                  >
                    <item.icon
                      className={cn(
                        "h-[15px] w-[15px] shrink-0",
                        active && "text-accent",
                      )}
                      strokeWidth={1.75}
                    />
                    {!collapsed ? (
                      <span className="truncate">{item.label}</span>
                    ) : null}
                  </NavLink>
                );
              })}
            </div>
          </div>
        ))}
      </nav>

      <div className="border-t border-line px-3 py-2">
        {collapsed ? (
          <div className="flex flex-col items-center gap-2">
            <button
              type="button"
              onClick={toggleTheme}
              title={isDark ? "Switch to Light mode" : "Switch to Dark mode"}
              className="rounded-lg p-1.5 text-muted hover:bg-line/50 hover:text-fg"
            >
              {isDark ? (
                <Sun className="h-4 w-4" />
              ) : (
                <Moon className="h-4 w-4" />
              )}
            </button>
            <StatusDot ok={unlocked} />
          </div>
        ) : (
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1.5 font-mono text-[9.5px] uppercase tracking-[0.1em] text-muted">
              <StatusDot ok={unlocked} /> Vault {unlocked ? "unlocked" : "locked"}
            </span>
            <div className="flex items-center gap-2">
              <span className="font-mono text-[9.5px] tabular-nums text-muted">
                {clock}
              </span>
              <button
                type="button"
                onClick={toggleTheme}
                title={isDark ? "Switch to Light mode" : "Switch to Dark mode"}
                className="rounded-md border border-line bg-card p-1 text-muted transition-colors hover:border-muted/50 hover:text-fg"
              >
                {isDark ? (
                  <Sun className="h-3.5 w-3.5" />
                ) : (
                  <Moon className="h-3.5 w-3.5" />
                )}
              </button>
            </div>
          </div>
        )}
      </div>

      {!collapsed ? (
        <div className="p-2.5 pt-0">
          <NavLink
            to="/settings"
            title="Profile & settings"
            className="flex w-full items-center gap-2.5 rounded-lg border border-line bg-card px-2.5 py-2 text-left transition-colors hover:border-muted/40"
          >
            <div className="flex h-7 w-7 shrink-0 items-center justify-center overflow-hidden rounded-md bg-accent/20 text-[11px] font-semibold text-accent">
              {profileName.slice(0, 2).toUpperCase()}
            </div>
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13px] font-medium">
                {profileName}
              </div>
            </div>
            <svg
              className="h-3.5 w-3.5 text-muted"
              viewBox="0 0 16 16"
              fill="none"
            >
              <path
                d="M4 6l4 4 4-4"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeLinecap="round"
              />
            </svg>
          </NavLink>
        </div>
      ) : null}
    </aside>
  );
}
