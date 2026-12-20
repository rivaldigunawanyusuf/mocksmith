import React, { useEffect, useState } from 'react';
import axios from 'axios';

export function ProductList() {
  const [products, setProducts] = useState<any[]>([]);
  useEffect(() => {
    axios.get('/api/products').then((res) => setProducts(res.data));
  }, []);
  const remove = (id: number) => fetch(`/api/products/${id}`, { method: 'DELETE' });
  return <button onClick={() => remove(1)}>Remove</button>;
}
