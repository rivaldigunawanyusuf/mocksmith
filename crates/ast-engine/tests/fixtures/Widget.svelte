<script lang="ts">
  import axios from 'axios';
  interface Widget { id: number; name: string; price?: number; }
  const client = axios.create({ baseURL: '/widgets-api' });
  async function load(id: number) {
    return client.get(`/items/${id}`);
  }
  async function save() {
    return fetch('/widgets', { method: 'POST' });
  }
</script>

<h1>Widget</h1>
