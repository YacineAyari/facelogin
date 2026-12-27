//! Partage d'un calcul entre les cœurs. Les threads attendent activement entre deux étapes d'un même calcul, puis
//! s'endorment. Seul fichier, avec `simd.rs`, où Rust ne peut pas vérifier lui-même la sécurité mémoire.
use std::cell::UnsafeCell;
use std::hint;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

/// Au plus autant de parts par étape : leur numéro tient sur 16 bits dans `state`.
const MAX_TASKS: usize = 0xffff;
/// Nombre d'essais avant de s'endormir (quelques dizaines de microsecondes).
const SPIN: u32 = 4000;

type Job<'a> = &'a (dyn Fn(usize) + Sync);

struct Shared {
    /// Numéro d'étape (32 bits), prochaine part (16 bits), nombre de parts (16 bits).
    state: AtomicU64,
    done: AtomicUsize,
    job: UnsafeCell<Option<Job<'static>>>,
    sleepers: AtomicUsize,
    lock: Mutex<()>,
    wake: Condvar,
    quit: AtomicBool,
}

// SAFETY: `job` est le seul champ non synchronisé. Il n'est écrit que par `Pool::run` (qui exige `&mut Pool`), quand
// aucune part n'est en cours, et n'est lu que par un thread qui détient une part non terminée (voir `Shared::work`).
unsafe impl Sync for Shared {}
// SAFETY: `Job` désigne une fonction `Sync` ; les autres champs sont `Send`.
unsafe impl Send for Shared {}

/// Arrête tout si une part panique : les autres threads l'attendraient pour toujours.
struct Bomb;
impl Drop for Bomb {
    fn drop(&mut self) {
        if thread::panicking() {
            std::process::abort();
        }
    }
}

fn available(state: u64) -> bool {
    (state >> 16) & 0xffff < state & 0xffff
}

impl Shared {
    /// Prend et exécute des parts tant qu'il en reste.
    fn work(&self) {
        let _bomb = Bomb;
        let mut state = self.state.load(Acquire);
        while available(state) {
            // La comparaison porte aussi sur le numéro d'étape : une part d'une étape finie ne peut pas être prise.
            match self.state.compare_exchange_weak(state, state + (1 << 16), AcqRel, Acquire) {
                Ok(_) => {
                    // SAFETY: cette part compte dans `done` seulement après l'appel ; d'ici là `Pool::run` attend, donc
                    // la fonction existe toujours et `job` n'est pas réécrit.
                    if let Some(job) = unsafe { *self.job.get() } {
                        job(((state >> 16) & 0xffff) as usize);
                    }
                    self.done.fetch_add(1, Release);
                    state = self.state.load(Acquire);
                }
                Err(now) => state = now,
            }
        }
    }

    fn worker(&self) {
        while !self.quit.load(Acquire) {
            self.work();
            let mut turns = 0;
            while turns < SPIN && !available(self.state.load(Acquire)) {
                hint::spin_loop();
                turns += 1;
            }
            if turns < SPIN {
                continue;
            }
            let mut guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
            self.sleepers.fetch_add(1, SeqCst);
            while !available(self.state.load(SeqCst)) && !self.quit.load(SeqCst) {
                guard = self.wake.wait(guard).unwrap_or_else(PoisonError::into_inner);
            }
            self.sleepers.fetch_sub(1, SeqCst);
        }
    }

    fn wake(&self) {
        if self.sleepers.load(SeqCst) > 0 {
            drop(self.lock.lock().unwrap_or_else(PoisonError::into_inner));
            self.wake.notify_all();
        }
    }
}

/// Un groupe de threads, dont celui qui appelle.
pub struct Pool {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// `threads` : nombre total de cœurs utilisés. S'il est impossible de créer un thread, on calcule avec moins.
    pub fn new(threads: usize) -> Self {
        let shared = Arc::new(Shared {
            state: AtomicU64::new(0),
            done: AtomicUsize::new(0),
            job: UnsafeCell::new(None),
            sleepers: AtomicUsize::new(0),
            lock: Mutex::new(()),
            wake: Condvar::new(),
            quit: AtomicBool::new(false),
        });
        let start = |_| {
            let shared = shared.clone();
            thread::Builder::new().name("modele".into()).spawn(move || shared.worker()).ok()
        };
        let threads = (1..threads.min(64)).filter_map(start).collect();
        Self { shared, threads }
    }

    /// Nombre de cœurs utilisés.
    pub fn threads(&self) -> usize {
        self.threads.len() + 1
    }

    /// Exécute `job(0)` … `job(tasks - 1)`, dans un ordre quelconque, et revient quand tout est fini.
    pub fn run(&mut self, tasks: usize, job: Job<'_>) {
        if self.threads.is_empty() || tasks <= 1 || tasks > MAX_TASKS {
            return (0..tasks).for_each(job);
        }
        let shared = &*self.shared;
        // SAFETY: seule la durée de vie change. La fonction n'est appelée que par une part prise dans cette étape, et on
        // ne sort d'ici qu'une fois toutes les parts finies (ou par l'arrêt du programme, voir `Bomb`).
        let job = unsafe { std::mem::transmute::<Job<'_>, Job<'static>>(job) };
        shared.done.store(0, Relaxed);
        // SAFETY: toutes les parts de l'étape précédente sont finies, donc aucun thread ne lit `job`.
        unsafe { *shared.job.get() = Some(job) };
        let step = (shared.state.load(Relaxed) >> 32).wrapping_add(1) & 0xffff_ffff;
        shared.state.store(step << 32 | tasks as u64, SeqCst);
        shared.wake();
        shared.work();
        let mut turns = 0_u32;
        while shared.done.load(Acquire) < tasks {
            turns += 1;
            if turns % 20_000 == 0 {
                thread::yield_now();
            }
            hint::spin_loop();
        }
    }

    /// Découpe `out` en morceaux de `size` valeurs (le dernier peut être plus court) et les remplit en parallèle.
    pub fn chunks(&mut self, out: &mut [f32], size: usize, fill: impl Fn(usize, &mut [f32]) + Sync) {
        struct Start(*mut f32);
        // SAFETY: l'adresse ne sert qu'à former des morceaux disjoints, un par part.
        unsafe impl Sync for Start {}
        impl Start {
            fn get(&self) -> *mut f32 {
                self.0
            }
        }
        let (len, size) = (out.len(), size.max(1));
        let start = Start(out.as_mut_ptr());
        self.run((len + size - 1) / size, &|i| {
            let from = i * size;
            // SAFETY: `from < len`, le morceau reste dans `out`, emprunté en exclusivité pendant tout `run` ; chaque
            // numéro de part n'est donné qu'une fois, donc deux morceaux ne se recouvrent jamais.
            fill(i, unsafe { std::slice::from_raw_parts_mut(start.get().add(from), size.min(len - from)) });
        });
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.quit.store(true, SeqCst);
        drop(self.shared.lock.lock().unwrap_or_else(PoisonError::into_inner));
        self.shared.wake.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
