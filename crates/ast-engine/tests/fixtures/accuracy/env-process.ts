const base = process.env.API_ORIGIN;

export async function listInvoices() {
  return fetch(`${base}/invoices`);
}

export async function getInvoice(id: string) {
  return fetch(`${base}/invoices/${id}`);
}
