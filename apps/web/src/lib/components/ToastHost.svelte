<script lang="ts">
	import { CircleX, CircleCheck, Info, X } from '@lucide/svelte';
	import { toasts } from '../state/toast.svelte';
</script>

<div
	class="pointer-events-none fixed top-4 right-4 z-[70] flex w-[min(380px,calc(100vw-32px))] flex-col items-end gap-2"
	aria-live="polite"
>
	{#each toasts.items as item (item.id)}
		<div
			class="pointer-events-auto flex w-full items-start gap-2.5 rounded-xl border border-line bg-surface px-3.5 py-3 text-[13px] leading-5 shadow-lg"
		>
			{#if item.tone === 'ok'}
				<CircleCheck size={16} class="mt-0.5 shrink-0 text-ok" />
			{:else if item.tone === 'err'}
				<CircleX size={16} class="mt-0.5 shrink-0 text-err" />
			{:else}
				<Info size={16} class="mt-0.5 shrink-0 text-info" />
			{/if}
			<div class="min-w-0 flex-1">
				<p class="break-words text-ink">{item.message}</p>
				{#if item.actionLabel}
					<button
						type="button"
						class="mt-1 text-[13px] font-medium text-accent underline-offset-2 hover:underline"
						onclick={() => toasts.runAction(item)}
					>
						{item.actionLabel}
					</button>
				{/if}
			</div>
			<button
				type="button"
				class="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
				onclick={() => toasts.dismiss(item.id)}
				aria-label="Dismiss notification"
			>
				<X size={14} />
			</button>
		</div>
	{/each}
</div>
