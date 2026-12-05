// Whether config.json is filled in enough to play: the zone and the gateway are the operator's
// own, so the page ships with them blank and refuses to start until they are set. Returns what
// is missing, in words for the person setting the page up, or "" when it is ready.
export function setupProblem(config) {
  const problems = [];
  const zone = String(config?.zone ?? "").trim();
  const port = Number(zone.slice(zone.lastIndexOf(":") + 1));
  if (!zone) {
    problems.push('"zone" (your zone as host:port, e.g. zone.example.org:5000)');
  } else if (!zone.includes(":") || zone.startsWith(":") || !Number.isInteger(port) || port < 1 || port > 65535) {
    problems.push(`"zone" must be host:port, not "${zone}"`);
  }
  const gateway = String(config?.gateway ?? "").trim();
  let url = null;
  try { url = new URL(gateway); } catch {}
  if (!gateway) {
    problems.push('"gateway" (your gateway\'s address, e.g. https://zone.example.org:4543/play/transport)');
  } else if (!url || url.protocol !== "https:") {
    problems.push(`"gateway" must be an https:// address, not "${gateway}"`);
  }
  for (const [key, value] of [["zone", zone], ["gateway", url?.hostname ?? ""]]) {
    if (/(^|\.)example\.(org|com|net)$/i.test(value.replace(/:\d+$/, ""))) {
      problems.push(`"${key}" is still the example address`);
    }
  }
  return problems.length ? `This page isn't set up yet. In config.json, set ${problems.join("; ")}.` : "";
}
