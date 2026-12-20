import React, { useEffect, useState } from 'react';
import axios from 'axios';

export function CheckoutSummary() {
  const [order, setOrder] = useState(null);
  useEffect(() => {
    axios.get('/api/v1/orders/active').then((res) => setOrder(res.data));
  }, []);
  const cancel = (id: number) => fetch(`/api/v1/orders/${id}`, { method: 'DELETE' });
  const save = (id: number) => axios.put(`/api/v1/orders/${id}`, { status: 'paid' });
  return <button onClick={() => cancel(1)}>Cancel</button>;
}
