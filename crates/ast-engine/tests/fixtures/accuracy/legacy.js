export async function ping() {
  await fetch("/api/legacy/ping");
}

export async function removeRecord(id) {
  return axios.delete("/api/legacy/records/" + id);
}

export function createRecord(data) {
  return axios.post("/api/legacy/records", data);
}
