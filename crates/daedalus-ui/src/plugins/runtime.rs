use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
};

use wasmi::{
    Caller, Config, EnforcedLimits, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
    TrapCode, TypedFunc,
    errors::{ErrorKind, InstantiationError},
};

use super::{Grant, PluginError, Status};

const MAX_MEMORY: usize = 1 << 20;
const FUEL: u64 = 100_000;
const QUEUE_SIZE: usize = 16;

#[derive(Clone, Copy, Default)]
struct Request {
    generation: u64,
    granted: [bool; 3],
    event: i32,
}

struct Context {
    limits: StoreLimits,
    current: Arc<AtomicU64>,
    request: Request,
    registered: [bool; 3],
}

impl Context {
    fn register(&mut self, grant: Grant) -> i32 {
        if self.request.generation != self.current.load(Ordering::Acquire)
            || !self.request.granted[grant as usize]
            || (grant == Grant::Shortcut && !self.request.granted[Grant::Action as usize])
        {
            return 1;
        }
        self.registered[grant as usize] = true;
        0
    }
}

pub(super) struct Runtime {
    store: Store<Context>,
    on_event: TypedFunc<i32, i32>,
}

impl Runtime {
    pub(super) fn new(bytes: &[u8]) -> Result<Self, PluginError> {
        let mut config = Config::default();
        config
            .allow_start_fn(false)
            .consume_fuel(true)
            .enforced_limits(EnforcedLimits::strict());
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).map_err(|error| match error.kind() {
            ErrorKind::Translation(_) => PluginError::Denied,
            ErrorKind::UserLimits(_) | ErrorKind::ImplementationLimits(_) => PluginError::Limit,
            _ => PluginError::Invalid,
        })?;
        let mut linker = Linker::new(&engine);
        for (name, grant) in [
            ("register_panel", Grant::Panel),
            ("register_action", Grant::Action),
            ("register_shortcut", Grant::Shortcut),
        ] {
            linker
                .func_wrap("dd_v1", name, move |mut caller: Caller<Context>| {
                    caller.data_mut().register(grant)
                })
                .map_err(|_| PluginError::Invalid)?;
        }
        let limits = StoreLimitsBuilder::new()
            .memories(1)
            .memory_size(MAX_MEMORY)
            .tables(1)
            .table_elements(4096)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            &engine,
            Context {
                limits,
                current: Arc::default(),
                request: Request::default(),
                registered: [false; 3],
            },
        );
        store.limiter(|context| &mut context.limits);
        // Start sections are forbidden during validation. Linking checks every import signature.
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|error| match error.kind() {
                ErrorKind::Linker(_)
                | ErrorKind::Instantiation(InstantiationError::FuncTypeMismatch { .. }) => {
                    PluginError::Denied
                }
                _ => PluginError::Limit,
            })?;
        let on_event = instance
            .get_typed_func::<i32, i32>(&store, "on_event")
            .map_err(|_| PluginError::Invalid)?;
        Ok(Self { store, on_event })
    }

    fn call(&mut self, request: Request) -> Result<i32, PluginError> {
        self.store.set_fuel(FUEL).map_err(|_| PluginError::Trap)?;
        let context = self.store.data_mut();
        context.request = request;
        context.registered = [false; 3];
        if request.generation != context.current.load(Ordering::Acquire) {
            return Err(PluginError::Denied);
        }
        self.on_event
            .call(&mut self.store, request.event)
            .map_err(|error| match error.as_trap_code() {
                Some(TrapCode::OutOfFuel | TrapCode::GrowthOperationLimited) => PluginError::Limit,
                _ => PluginError::Trap,
            })
    }
}

struct Response {
    request: Request,
    result: Result<i32, PluginError>,
    registered: [bool; 3],
}

pub(super) struct Worker {
    pub status: Status,
    current: Arc<AtomicU64>,
    requests: SyncSender<Request>,
    replies: Receiver<Response>,
    pending: usize,
    needs_registration: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.current.store(0, Ordering::Release);
    }
}

impl Worker {
    pub(super) fn has_pending(&self) -> bool {
        self.pending != 0 || self.needs_registration
    }

    pub fn spawn(mut runtime: Runtime, status: Status) -> Result<Self, PluginError> {
        let current = runtime.store.data().current.clone();
        current.store(status.generation, Ordering::Release);
        let (requests, queue) = sync_channel(QUEUE_SIZE);
        let (tx, replies) = sync_channel(QUEUE_SIZE);
        std::thread::Builder::new()
            .name("plugin".into())
            .spawn(move || {
                for request in queue {
                    let result = runtime.call(request);
                    let registered = runtime.store.data().registered;
                    if tx
                        .send(Response {
                            request,
                            result,
                            registered,
                        })
                        .is_err()
                        || matches!(result, Err(PluginError::Trap | PluginError::Limit))
                    {
                        break;
                    }
                }
            })
            .map_err(|_| PluginError::Limit)?;
        Ok(Self {
            status,
            current,
            requests,
            replies,
            pending: 0,
            needs_registration: false,
        })
    }

    pub fn change(
        &mut self,
        grant: Grant,
        enabled: bool,
        generation: u64,
    ) -> Result<(), PluginError> {
        if let Some(error) = self.status.error {
            return Err(error);
        }
        self.current.store(generation, Ordering::Release);
        self.status.generation = generation;
        self.status.granted[grant as usize] = enabled;
        self.status.registered[grant as usize] = false;
        if grant == Grant::Action {
            self.status.registered[Grant::Shortcut as usize] = false;
        }
        // Revocation cannot depend on the availability of queue slots.
        self.needs_registration = self.status.granted.contains(&true);
        self.register_if_ready()
    }

    fn register_if_ready(&mut self) -> Result<(), PluginError> {
        if self.needs_registration && self.pending < QUEUE_SIZE {
            self.enqueue(0)?;
            self.needs_registration = false;
        }
        Ok(())
    }

    pub fn enqueue(&mut self, event: i32) -> Result<(), PluginError> {
        if let Some(error) = self.status.error {
            return Err(error);
        }
        if !matches!(event, 0 | 1) {
            return Err(PluginError::Invalid);
        }
        if event == 1 && !self.status.registered(Grant::Action) {
            return Err(PluginError::Denied);
        }
        // Bound all unconsumed events, including completed responses.
        if self.pending == QUEUE_SIZE {
            return Err(PluginError::Limit);
        }
        self.requests
            .try_send(Request {
                generation: self.status.generation,
                granted: self.status.granted,
                event,
            })
            .map_err(|_| PluginError::Trap)?;
        self.pending += 1;
        Ok(())
    }

    fn stop(&mut self, error: PluginError) {
        self.status.error = Some(error);
        self.status.registered = [false; 3];
        self.status.granted = [false; 3];
        self.pending = 0;
        self.needs_registration = false;
    }

    fn publish(&mut self, reply: Response) {
        self.pending -= 1;
        if let Err(error @ (PluginError::Trap | PluginError::Limit)) = reply.result {
            self.stop(error);
        } else if reply.request.generation == self.status.generation
            && let Ok(value) = reply.result
        {
            self.status.value = value;
            if reply.request.event == 0 {
                self.status.registered = reply.registered;
            }
        }
    }

    pub fn poll(&mut self) -> bool {
        let before = self.pending;
        while self.pending > 0 {
            match self.replies.try_recv() {
                Ok(reply) => self.publish(reply),
                Err(TryRecvError::Disconnected) => self.stop(PluginError::Trap),
                Err(TryRecvError::Empty) => break,
            }
        }
        let changed = self.pending != before;
        if let Err(error) = self.register_if_ready() {
            self.stop(error);
        }
        changed
    }

    pub fn invoke(&mut self, event: i32) -> Result<i32, PluginError> {
        // Complete any automatic registrations first, even if a full queue deferred them.
        self.drain();
        self.register_if_ready()?;
        self.drain();
        self.enqueue(event)?;
        self.drain();
        self.status.error.map_or(Ok(self.status.value), Err)
    }

    fn drain(&mut self) {
        while self.pending > 0 {
            match self.replies.recv() {
                Ok(reply) => self.publish(reply),
                Err(_) => self.stop(PluginError::Trap),
            }
        }
    }
}
