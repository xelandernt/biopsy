use pyo3::prelude::*;

mod key;
mod scan;
mod scope;

#[pymodule]
mod _native {
    use super::*;
    use crate::scan::{Diagnostic, Scanner};

    #[pyclass]
    #[derive(Default)]
    struct ScanSession {
        scanner: Scanner,
    }

    #[pymethods]
    impl ScanSession {
        #[new]
        fn new() -> Self {
            Self::default()
        }

        fn add_file(&mut self, path: &str, source: &str) -> Vec<Diagnostic> {
            self.scanner.add_file(path, source)
        }

        fn groups(&self) -> Vec<Vec<(String, usize, String)>> {
            self.scanner
                .groups()
                .into_iter()
                .map(|group| {
                    group
                        .into_iter()
                        .map(|(path, line, name)| (path.to_string(), line, name))
                        .collect()
                })
                .collect()
        }
    }
}
