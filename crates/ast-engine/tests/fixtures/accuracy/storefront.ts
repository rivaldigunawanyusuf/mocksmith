import axios from 'axios';

const API_BASE = import.meta.env.VITE_API_URL;
const api = axios.create({ baseURL: '/api/v2' });

export async function fetchCatalog() {
  return fetch(`${API_BASE}/catalog`);
}

export async function fetchProduct(id: number) {
  return fetch(`${API_BASE}/catalog/${id}`);
}

export async function createCartItem() {
  return fetch('/api/v1/cart/items', { method: 'POST', body: '{}' });
}

export async function updateCartItem(id: number) {
  return axios.patch('/api/v1/cart/items/' + id, { quantity: 2 });
}

export async function removeCartItem(id: number) {
  return api.delete(`/cart/items/${id}`);
}

export async function listRecommendations() {
  return api.get('/recommendations');
}

export async function placeOrder() {
  return axios({ method: 'POST', url: '/api/v1/orders' });
}

export async function dynamicReport() {
  return fetch(buildReportUrl());
}
