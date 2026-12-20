<script lang="ts">
  import axios from 'axios';
  interface CartItem { id: number; productId: number; quantity: number; }
  const client = axios.create({ baseURL: '/cart-api' });
  async function loadCart(id: number) {
    return client.get(`/carts/${id}`);
  }
  async function addItem(cartId: number) {
    return fetch(`/cart-api/carts/${cartId}/items`, { method: 'POST' });
  }
</script>

<div class="cart">Cart</div>
