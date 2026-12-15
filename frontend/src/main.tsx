import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { createRootRoute, createRoute, createRouter, lazyRouteComponent, Outlet, RouterProvider } from "@tanstack/react-router";
import "@fontsource-variable/inter";
import "./index.css";
import { api, ApiError, type Me, type SetupStatus } from "./lib/api";
import { applyAccent, applyTheme } from "./lib/theme";

// A page-change animation is cancelled when the viewport changes mid-way (phone
// keyboard, rotation). The navigation itself still happens, so this is not an error.
window.addEventListener("unhandledrejection", (e) => {
  if (e.reason instanceof DOMException && /transition/i.test(e.reason.message)) e.preventDefault();
});
import { Layout } from "./components/Layout";
import { Skeleton, ToastProvider } from "./components/ui";
import { LoginPage, SetupPage } from "./pages/Auth";
import { HomePage } from "./pages/Home";
import { SecurityPage } from "./pages/Security";
import { SettingsPage } from "./pages/Settings";
import { AiAccessPage } from "./pages/AiAccess";
import { ProjectsPage } from "./pages/Projects";
import { NewProjectPage } from "./pages/NewProject";
import { ProjectPage } from "./pages/Project";
import { DatabasesPage } from "./pages/Databases";
import { BackupsPage } from "./pages/Backups";
import { ServerPage } from "./pages/Server";
import { ServicesPage } from "./pages/Services";
import { ContainerProjectPage, ContainersPage, NewContainerPage } from "./pages/Containers";

applyTheme();
applyAccent();

const qc = new QueryClient({
  defaultOptions: {
    queries: {
      retry: (n, e) => !(e instanceof ApiError && e.status > 0 && e.status < 500) && n < 2,
      refetchOnWindowFocus: true,
      staleTime: 2000,
    },
  },
});

function useMe() {
  return useQuery({
    queryKey: ["me"],
    queryFn: async () => {
      try {
        return await api.get<Me>("/auth/me");
      } catch (e) {
        if (e instanceof ApiError && e.status === 401) return null;
        throw e;
      }
    },
  });
}

function Gate() {
  const me = useMe();
  const setup = useQuery({ queryKey: ["setup"], queryFn: () => api.get<SetupStatus>("/setup/status"), enabled: me.data === null });
  if (me.isPending || (me.data === null && setup.isPending)) {
    return <div className="flex h-full items-center justify-center"><Skeleton className="h-64 w-80" /></div>;
  }
  if (me.error) return <div className="p-8 text-center">Cannot reach the panel. <button className="underline" onClick={() => me.refetch()}>Retry</button></div>;
  if (!me.data) {
    const product = setup.data?.product ?? "NanoPanel";
    return setup.data?.needs_setup ? <SetupPage product={product} /> : <LoginPage product={product} />;
  }
  document.title = me.data.product;
  return <Layout me={me.data} />;
}

function MePage({ page: Page }: { page: React.ComponentType<{ me: Me }> }) {
  const me = useMe();
  return me.data ? <Page me={me.data} /> : null;
}

const rootRoute = createRootRoute({ component: () => <Outlet /> });
const appRoute = createRoute({ getParentRoute: () => rootRoute, id: "app", component: Gate });
const projectsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/projects",
  validateSearch: (s: Record<string, unknown>): { folder?: string } => (typeof s.folder === "string" && s.folder ? { folder: s.folder } : {}),
  component: function ProjectsRouteView() {
    const { folder } = projectsRoute.useSearch();
    return <ProjectsPage folder={folder} />;
  },
});
const projectRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/projects/$name",
  component: function ProjectRouteView() {
    const { name } = projectRoute.useParams();
    return <ProjectPage key={name} name={name} />;
  },
});
const containerRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/containers/$name",
  component: function ContainerRouteView() {
    const { name } = containerRoute.useParams();
    return <ContainerProjectPage key={name} />;
  },
});
const routes = [
  createRoute({ getParentRoute: () => appRoute, path: "/", component: () => <MePage page={HomePage} /> }),
  projectsRoute,
  createRoute({ getParentRoute: () => appRoute, path: "/projects/new", component: NewProjectPage, validateSearch: (s: Record<string, unknown>): { folder?: string } => (typeof s.folder === "string" ? { folder: s.folder } : {}) }),
  projectRoute,
  createRoute({ getParentRoute: () => appRoute, path: "/containers", component: ContainersPage }),
  createRoute({ getParentRoute: () => appRoute, path: "/containers/new", component: NewContainerPage }),
  containerRoute,
  createRoute({ getParentRoute: () => appRoute, path: "/databases", component: DatabasesPage }),
  createRoute({ getParentRoute: () => appRoute, path: "/databases/mariadb", component: lazyRouteComponent(() => import("./pages/Mariadb"), "MariadbDetailsPage") }),
  createRoute({ getParentRoute: () => appRoute, path: "/databases/postgresql", component: lazyRouteComponent(() => import("./pages/Postgres"), "PostgresDetailsPage") }),
  createRoute({ getParentRoute: () => appRoute, path: "/monitoring", component: lazyRouteComponent(() => import("./pages/Monitoring"), "MonitoringPage") }),
  createRoute({ getParentRoute: () => appRoute, path: "/backups", component: BackupsPage }),
  createRoute({ getParentRoute: () => appRoute, path: "/server", component: ServerPage }),
  createRoute({ getParentRoute: () => appRoute, path: "/services", component: ServicesPage }),
  createRoute({ getParentRoute: () => appRoute, path: "/security", component: SecurityPage }),
  createRoute({ getParentRoute: () => appRoute, path: "/settings", component: () => <MePage page={SettingsPage} /> }),
  createRoute({ getParentRoute: () => appRoute, path: "/ai-access", component: AiAccessPage }),
];
const router = createRouter({
  defaultViewTransition: true,
  routeTree: rootRoute.addChildren([appRoute.addChildren(routes)]),
  defaultNotFoundComponent: () => <div className="p-8 text-center text-[var(--muted)]">Page not found.</div>,
});

declare module "@tanstack/react-router" {
  interface Register { router: typeof router }
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={qc}>
      <ToastProvider>
        <RouterProvider router={router} />
      </ToastProvider>
    </QueryClientProvider>
  </StrictMode>,
);
