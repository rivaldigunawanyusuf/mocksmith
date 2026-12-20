// Transient toasts with optional actions such as Undo.

export type ToastTone = 'info' | 'ok' | 'err';

export interface ToastItem {
	id: number;
	message: string;
	tone: ToastTone;
	actionLabel?: string;
	onAction?: () => void;
}

class ToastStore {
	items = $state<ToastItem[]>([]);
	private nextId = 1;

	push(
		message: string,
		options: { tone?: ToastTone; actionLabel?: string; onAction?: () => void } = {}
	): number {
		const id = this.nextId++;
		const tone = options.tone ?? 'info';
		this.items = [
			...this.items,
			{ id, message, tone, actionLabel: options.actionLabel, onAction: options.onAction }
		];
		const ttl = options.actionLabel ? 9000 : 4500;
		window.setTimeout(() => this.dismiss(id), ttl);
		return id;
	}

	dismiss(id: number): void {
		this.items = this.items.filter((item) => item.id !== id);
	}

	runAction(item: ToastItem): void {
		item.onAction?.();
		this.dismiss(item.id);
	}
}

export const toasts = new ToastStore();
