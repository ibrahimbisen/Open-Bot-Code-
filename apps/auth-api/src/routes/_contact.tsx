import { createFileRoute, Outlet, useMatch } from "@tanstack/solid-router";
import { Show } from "solid-js";
import { ContactPage } from "../components/contact/ContactPage";

const PAGE_ROUTES = ["/_contact/contact", "/_contact/ru/contact", "/_contact/tr/contact"] as const;

export const Route = createFileRoute("/_contact")({
  component: ContactLayout,
});

function ContactLayout() {
  const pages = PAGE_ROUTES.map((from) => useMatch({ from, shouldThrow: false, select: (match) => match.loaderData }));
  const page = () => pages.map((match) => match()).find((data) => data !== undefined);
  return (
    <>
      <Show when={page()}>{(data) => <ContactPage lang={data().lang} text={data().text} />}</Show>
      <Outlet />
    </>
  );
}
