export async function saveLegacy(data) {
  await fetch("/api/legacy", { method: "PUT", body: JSON.stringify(data) });
}

export function createLegacy(data) {
  return axios.post("/api/legacy", data);
}
