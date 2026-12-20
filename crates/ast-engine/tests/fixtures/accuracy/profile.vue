<template>
  <section class="profile">{{ user?.name }}</section>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue';
import axios from 'axios';

const user = ref(null);
onMounted(async () => {
  const res = await axios.get('/api/v1/profile');
  user.value = res.data;
});

async function saveProfile() {
  await fetch('/api/v1/profile', { method: 'PUT', body: '{}' });
}

async function uploadAvatar() {
  const url = `${getCdnBase()}/avatar`;
  await fetch(url, { method: 'POST' });
}
</script>
