import { spawn, type ChildProcess } from "node:child_process";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

const PORT = 8791;
const ORIGIN = "https://quantifynance.example";
const TOKEN = "t0ken";
const base = `http://127.0.0.1:${PORT}`;
const auth = { Authorization: `Bearer ${TOKEN}` };
const tab = (path: string, init: RequestInit = {}) => fetch(`${base}${path}?token=${TOKEN}`, { ...init, headers: { Origin: ORIGIN, ...init.headers } });

test.describe("bridge.py", () => {
  let bridge: ChildProcess;
  test.beforeAll(async () => {
    const file = fileURLToPath(new URL("../public/bridge.py", import.meta.url));
    bridge = spawn("python3", [file, "--token", TOKEN, "--origin", ORIGIN, "--port", String(PORT)], { stdio: ["ignore", "pipe", "ignore"] });
    await new Promise((ok) => bridge.stdout!.once("data", ok));
  });
  test.afterAll(() => {
    bridge.kill();
  });

  test("rejects a wrong token and a foreign origin", async () => {
    expect((await fetch(`${base}/tools`, { headers: { Authorization: "Bearer nope" } })).status).toBe(403);
    expect((await fetch(`${base}/tools`, { headers: { ...auth, Origin: "https://evil.example" } })).status).toBe(403);
  });

  test("answers 503 before a tab announced its tools", async () => {
    const r = await fetch(`${base}/call`, { method: "POST", headers: auth, body: JSON.stringify({ tool: "get_state" }) });
    expect(r.status).toBe(503);
  });

  test("relays a call to the tab and its reply back, with the tab's tool list", async () => {
    await tab("/tab/tools", { method: "POST", body: JSON.stringify([{ name: "get_state" }]) });
    expect(await (await fetch(`${base}/tools`, { headers: auth })).json()).toEqual([{ name: "get_state" }]);
    const agent = fetch(`${base}/call`, { method: "POST", headers: auth, body: JSON.stringify({ tool: "get_state", args: {}, why: "look" }) });
    const next = await tab("/tab/next");
    expect(next.headers.get("access-control-allow-origin")).toBe(ORIGIN);
    const msg = await next.json();
    expect(msg).toMatchObject({ tool: "get_state", why: "look" });
    await tab(`/tab/reply/${msg.id}`, { method: "POST", body: JSON.stringify({ result: "ok" }) });
    expect(await (await agent).json()).toEqual({ result: "ok" });
  });
});

test("an agent that starts the bridge opens the page at #agent=<token> and is connected without a paste", async ({ page, baseURL }) => {
  const port = 8792, token = "0123456789abcdef0123456789abcdef";
  const file = fileURLToPath(new URL("../public/bridge.py", import.meta.url));
  const bridge = spawn("python3", [file, "--token", token, "--origin", baseURL!, "--port", String(port)], { stdio: ["ignore", "pipe", "ignore"] });
  try {
    await new Promise((ok) => bridge.stdout!.once("data", ok));
    await page.goto(`/?port=${port}#agent=${token}`);
    await expect(page.getByRole("button", { name: /^Agent connected/ })).toBeVisible();
    expect(new URL(page.url()).hash).toBe("");
    const r = await fetch(`http://127.0.0.1:${port}/call`, { method: "POST", headers: { Authorization: `Bearer ${token}` }, body: JSON.stringify({ tool: "get_state", args: {} }) });
    expect(Object.keys(await r.json())).toEqual(["result"]);
  } finally {
    bridge.kill();
  }
});
