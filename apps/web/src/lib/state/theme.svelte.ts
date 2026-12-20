// Theme preference (dark default, light toggle, system) persisted in localStorage.

export type ThemeMode = 'dark' | 'light' | 'system';

class ThemeStore {
	mode = $state<ThemeMode>('system');
	dark = $state(true);

	init(): void {
		if (typeof window === 'undefined') return;
		const saved = window.localStorage.getItem('ms-theme');
		this.mode = saved === 'dark' || saved === 'light' ? saved : 'system';
		this.apply();
		window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
			if (this.mode === 'system') this.apply();
		});
	}

	set(mode: ThemeMode): void {
		this.mode = mode;
		if (typeof window !== 'undefined') window.localStorage.setItem('ms-theme', mode);
		this.apply();
	}

	apply(): void {
		if (typeof window === 'undefined') return;
		const prefersDark = window.matchMedia('(prefers-color-scheme: dark)').matches;
		this.dark = this.mode === 'dark' || (this.mode === 'system' && prefersDark);
		document.documentElement.classList.toggle('dark', this.dark);
	}

	toggle(): void {
		this.set(this.dark ? 'light' : 'dark');
	}
}

export const theme = new ThemeStore();
