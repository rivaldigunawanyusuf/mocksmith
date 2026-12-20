import axios from 'axios';

const api = axios.create({ baseURL: '/api/v1' });

export interface User {
  id: number;
  email: string;
  website_url?: string;
  role: 'admin' | 'member' | 'guest';
  createdAt: Date;
  bio: string | null;
  active: boolean;
  settings: Record<string, unknown>;
}

export type Order = {
  id: number;
  userId: number;
  status: 'pending' | 'paid';
  total: number;
  note?: string;
};

export async function listUsers() {
  const response = await fetch('/api/users');
  return response.json();
}

export async function listUsersAgain() {
  return fetch('/api/users');
}

export async function createUser(payload: User) {
  return fetch('/api/users', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

export async function getUser(userId: number) {
  const res = await api.get(`/users/${userId}`);
  return res.data;
}

export async function updateUser(id: number) {
  await axios.patch('/api/users/' + id, { name: 'x' });
}

export async function removeUser(id: number) {
  await axios.delete(`/api/users/${id}`);
}

export async function createOrder() {
  return axios({ method: 'POST', url: '/api/orders' });
}

export async function searchItems() {
  return fetch('/api/items?page=1');
}

export function unresolvedUrl() {
  return fetch(buildUrl());
}
