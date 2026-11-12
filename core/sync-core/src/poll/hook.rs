#[cfg(any(test, feature = "testing"))]
#[derive(Default)]
pub(super) struct WriteHook(std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>);

#[cfg(any(test, feature = "testing"))]
impl WriteHook {
    pub fn set(&self, hook: impl FnOnce() + Send + 'static) {
        *self.0.lock().unwrap() = Some(Box::new(hook));
    }

    pub fn run(&self) {
        if let Some(hook) = self.0.lock().unwrap().take() {
            hook();
        }
    }
}

#[cfg(not(any(test, feature = "testing")))]
#[derive(Default)]
pub(super) struct WriteHook;

#[cfg(not(any(test, feature = "testing")))]
impl WriteHook {
    pub fn run(&self) {}
}
