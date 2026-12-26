use pyo3::prelude::*;

mod async_blocking;
mod complexity;
mod discovery;
mod exception_fallback;
mod key;
mod loop_io;
mod module_size;
mod parse;
mod protocols;
mod scan;
mod scope;
mod similarity;

#[pymodule]
mod _native {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::*;
    use crate::scan::{Diagnostic, ReviewCheck, ReviewFinding, ScanChecks, Scanner};
    use crate::{protocols, similarity::Algorithm};

    type Location = (String, usize, String);
    type SimilarityGroup = (u16, usize, Vec<Location>);
    type FileChecks = (Vec<Diagnostic>, Option<usize>, Vec<(usize, String, usize)>);

    #[pyfunction]
    fn discover_python_files(
        py: Python<'_>,
        root: PathBuf,
        respect_gitignore: bool,
    ) -> Vec<(OsString, Option<String>)> {
        // OsString becomes a Python str using PyO3's filesystem-aware conversion.
        py.detach(|| discovery::discover(&root, respect_gitignore))
    }

    #[pyclass]
    struct ScanSession {
        scanner: Scanner,
        min_similarity: u8,
    }

    #[pymethods]
    impl ScanSession {
        #[new]
        #[pyo3(signature = (min_similarity=100, *, review=None))]
        fn new(min_similarity: u8, review: Option<&str>) -> PyResult<Self> {
            if !(1..=100).contains(&min_similarity) {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "min_similarity must be between 1 and 100",
                ));
            }
            let review = match review {
                None => None,
                Some("exceptions") => Some(ReviewCheck::ExceptionFallback),
                Some("loops") => Some(ReviewCheck::LoopIo),
                Some("blocking") => Some(ReviewCheck::AsyncBlocking),
                Some(_) => {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "unknown review check",
                    ));
                }
            };
            Ok(Self {
                scanner: Scanner::new(min_similarity < 100).with_review(review),
                min_similarity,
            })
        }

        fn add_file(&mut self, path: &str, source: &str) -> Vec<Diagnostic> {
            self.scanner.add_file(path, source)
        }

        #[pyo3(signature = (path, source, similarity, module_size, complexity, protocol_module=None))]
        fn check_file(
            &mut self,
            path: &str,
            source: &str,
            similarity: bool,
            module_size: bool,
            complexity: bool,
            protocol_module: Option<(&str, bool)>,
        ) -> FileChecks {
            let result = self.scanner.check_file(
                path,
                source,
                ScanChecks {
                    similarity,
                    module_size,
                    complexity,
                },
                protocol_module,
            );
            (result.diagnostics, result.module_lines, result.complexities)
        }

        fn protocol_findings(
            &self,
            py: Python<'_>,
            structural: bool,
            stdlib: &str,
        ) -> PyResult<Vec<protocols::Finding>> {
            let stdlib = match stdlib {
                "none" => protocols::Stdlib::None,
                "referenced" => protocols::Stdlib::Referenced,
                "all" => protocols::Stdlib::All,
                _ => {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "expected none, referenced, or all for standard-library protocol coverage",
                    ));
                }
            };
            Ok(py.detach(|| self.scanner.protocol_findings(structural, stdlib)))
        }

        fn review_findings(&self, py: Python<'_>) -> Vec<ReviewFinding> {
            py.detach(|| self.scanner.review_findings())
        }

        fn similarity_groups(
            &self,
            py: Python<'_>,
            algorithm: &str,
        ) -> PyResult<Vec<SimilarityGroup>> {
            let algorithm = match algorithm {
                "complete-linkage" => Algorithm::CompleteLinkage,
                "connected-components" => Algorithm::ConnectedComponents,
                _ => {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "expected complete-linkage or connected-components",
                    ));
                }
            };
            py.detach(|| {
                let groups =
                    self.scanner
                        .similarity_groups(self.min_similarity, algorithm, || {
                            Python::attach(|py| py.check_signals())
                        })?;
                Ok(groups
                    .into_iter()
                    .map(|group| {
                        let locations = group
                            .occurrences
                            .into_iter()
                            .map(|(path, line, name)| (path.to_string(), line, name))
                            .collect();
                        (group.score, group.statements, locations)
                    })
                    .collect())
            })
        }
    }
}
