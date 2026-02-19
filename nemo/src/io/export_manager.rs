//! This module contains the [ExportManager].
use std::{
    fs::{OpenOptions, create_dir_all},
    io::{ErrorKind, Write},
    path::PathBuf,
};

use crate::{error::Error, rule_model::components::tag::Tag};

use nemo_physical::{datavalues::AnyDataValue, resource::Resource};
use sanitise_file_name::{Options, sanitise_with_options};

use super::{
    compression_format::CompressionFormat,
    formats::{Export, ExportHandler},
};

/// Main object for exporting data to files.
#[derive(Debug, Default)]
pub struct ExportManager {
    /// The base path for writing files.
    base_path: PathBuf,
    /// Overwrite files, note that the target folder will be emptied if `overwrite` is set to [true].
    overwrite: bool,
    /// If `true`, then writing operations will not be performed. The object can still be used for validation etc.
    disable_write: bool,
    /// Compression format to be used by default.
    default_compression_format: CompressionFormat,
}

impl ExportManager {
    /// Use the given path as a base path.
    pub fn set_base_path(mut self, path: PathBuf) -> Self {
        self.base_path = path;
        self
    }

    /// Define if existing files should be overwritten
    /// or not.
    pub fn overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }

    /// Define if gzip compression should be the default
    /// choice.
    pub fn compress(mut self, compress: bool) -> Self {
        self.default_compression_format = if compress {
            CompressionFormat::GZip
        } else {
            CompressionFormat::None
        };
        self
    }

    /// Disable writing. Writing operations will not be performed, but
    /// data will still be validated.
    pub fn disable_write(mut self) -> Self {
        self.disable_write = true;
        self
    }

    /// Returns true if writing has been disabled.
    pub fn write_disabled(&self) -> bool {
        self.disable_write
    }

    /// Validates the given [ExportHandler].
    /// This also checks whether the specified file could (likely) be written.
    pub fn validate(&self, _predicate: &Tag, handler: &Export) -> Result<(), Error> {
        let resource = handler.resource();

        if resource.is_pipe() {
            return Ok(());
        };

        let path = self.sanitized_path(resource, !handler.is_compressed());

        let meta_info = path.metadata();
        if let Err(err) = meta_info {
            if err.kind() == ErrorKind::NotFound {
                Ok(())
            } else {
                Err(Error::IO(err))
            }
        } else if self.overwrite || self.disable_write {
            Ok(())
        } else {
            Err(Error::IOExists {
                error: ErrorKind::AlreadyExists.into(),
                path,
            })
        }
    }

    /// Get the output file path for the given (unsanitized) file name.
    ///
    /// This is a complete path (based on our base path),
    /// which includes all extensions.
    fn sanitized_path(&self, resource: &Resource, add_compression: bool) -> PathBuf {
        let mut pred_path = self.base_path.to_path_buf();

        let sanitize_options = Options::<Option<char>> {
            url_safe: true,
            ..Default::default()
        };

        let file_name_unsanitized = resource.to_string();

        let file_name = sanitise_with_options(&file_name_unsanitized, &sanitize_options);

        pred_path.push(file_name);

        if add_compression && let Some(ext) = self.default_compression_format.extension() {
            pred_path.add_extension(ext);
        }

        pred_path
    }

    /// Create a writer based on an export handler. The predicate is used to
    /// obtain a default file name if needed.
    ///
    /// This function may already create directories, and should not be used if
    /// [ExportManager::disable_write] is `true`.
    fn writer(&self, export_handler: &Export, predicate: &Tag) -> Result<Box<dyn Write>, Error> {
        let resource = export_handler.resource();
        let writer: Box<dyn Write> = if resource.is_pipe() {
            Box::new(std::io::stdout().lock())
        } else {
            let output_path = self.sanitized_path(resource, !export_handler.is_compressed());

            log::info!("Exporting predicate \"{predicate}\" to {output_path:?}");

            if let Some(parent) = output_path.parent() {
                create_dir_all(parent)?;
            }

            Box::new(Self::open_options(self.overwrite).open(output_path)?)
        };

        if resource.supports_compression() && !export_handler.is_compressed() {
            Ok(self
                .default_compression_format
                .implementation()
                .compress(writer))
        } else {
            Ok(writer)
        }
    }

    /// Export a (possibly empty) table according to the given [ExportHandler],
    /// and direct output into the given writer.
    ///
    /// Nothing is written if writing is disabled.
    ///
    /// If this operation succeeds, then it returns `Ok(true)` if the resource is stdout
    /// and `Ok(false)` otherwise.
    pub fn export_table<'a>(
        &self,
        predicate: &Tag,
        export_handler: &Export,
        table: Option<impl Iterator<Item = Vec<AnyDataValue>> + 'a>,
    ) -> Result<bool, Error> {
        if self.disable_write {
            return Ok(false);
        }

        let writer = self.writer(export_handler, predicate)?;

        if let Some(table) = table {
            let table_writer = export_handler.writer(writer)?;
            table_writer.export_table_data(Box::new(table))?;
        }

        Ok(export_handler.resource().is_pipe())
    }

    /// Export a (possibly empty) table according to the given [ExportHandler],
    /// and directly output into the given writer.
    ///
    /// This function ignores `ExportManager::disable_write` and `ExportManager::default_compression_format`.
    pub fn export_table_with_writer<'a>(
        &self,
        writer: Box<dyn Write>,
        export_handler: &impl ExportHandler,
        table: Option<impl Iterator<Item = Vec<AnyDataValue>> + 'a>,
    ) -> Result<(), Error> {
        if let Some(table) = table {
            let table_writer = export_handler.writer(writer)?;
            table_writer.export_table_data(Box::new(table))?;
        }

        Ok(())
    }

    /// Export a table to a [String] using the given [ExportHandler].
    ///
    /// This is useful for programmatic export without writing to files.
    ///
    /// # Example
    /// ```ignore
    /// use nemo::io::{ExportManager, formats::rdf::{RdfHandler, RdfVariant}};
    ///
    /// let handler = RdfHandler::new(RdfVariant::NTriples);
    /// let export_manager = ExportManager::default();
    /// let ntriples_string = export_manager.export_to_string(&handler, Some(triples_iter))?;
    /// ```
    pub fn export_to_string<'a>(
        &self,
        export_handler: &impl ExportHandler,
        table: Option<impl Iterator<Item = Vec<AnyDataValue>> + 'a>,
    ) -> Result<String, Error> {
        use std::sync::{Arc, Mutex};

        let buffer = Arc::new(Mutex::new(Vec::new()));

        if let Some(table) = table {
            let writer = SharedVecWriter(Arc::clone(&buffer));
            let table_writer = export_handler.writer(Box::new(writer))?;
            table_writer.export_table_data(Box::new(table))?;
        }

        let output = Arc::try_unwrap(buffer)
            .expect("buffer should have single owner after export")
            .into_inner()
            .expect("mutex should not be poisoned");

        String::from_utf8(output).map_err(|e| {
            Error::IO(std::io::Error::new(
                ErrorKind::InvalidData,
                e.to_string(),
            ))
        })
    }

    /// Provide suitable options writing to files under the given settings.
    fn open_options(overwrite: bool) -> OpenOptions {
        let mut options = OpenOptions::new();
        options.write(true);

        if overwrite {
            options.create(true).truncate(true);
        } else {
            options.create_new(true);
        };

        options
    }
}

/// A writer that wraps a shared `Vec<u8>` for in-memory export.
struct SharedVecWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Write for SharedVecWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut vec = self.0.lock().expect("mutex should not be poisoned");
        vec.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::formats::{
        dsv::DsvHandler,
        rdf::{RdfHandler, RdfVariant},
    };

    #[test]
    fn test_export_to_string_ntriples() {
        let triples = vec![
            vec![
                AnyDataValue::new_iri("http://example.org/Cat".to_string()),
                AnyDataValue::new_iri("http://www.w3.org/2000/01/rdf-schema#subClassOf".to_string()),
                AnyDataValue::new_iri("http://example.org/Animal".to_string()),
            ],
            vec![
                AnyDataValue::new_iri("http://example.org/Dog".to_string()),
                AnyDataValue::new_iri("http://www.w3.org/2000/01/rdf-schema#subClassOf".to_string()),
                AnyDataValue::new_iri("http://example.org/Animal".to_string()),
            ],
        ];

        let handler = RdfHandler::new(RdfVariant::NTriples);
        let export_manager = ExportManager::default();
        let result = export_manager
            .export_to_string(&handler, Some(triples.into_iter()))
            .unwrap();

        assert!(result.contains("<http://example.org/Cat>"));
        assert!(result.contains("<http://www.w3.org/2000/01/rdf-schema#subClassOf>"));
        assert!(result.contains("<http://example.org/Animal>"));
        assert!(result.contains("<http://example.org/Dog>"));
    }

    #[test]
    fn test_export_to_string_turtle() {
        let triples = vec![vec![
            AnyDataValue::new_iri("http://example.org/Cat".to_string()),
            AnyDataValue::new_iri("http://www.w3.org/2000/01/rdf-schema#subClassOf".to_string()),
            AnyDataValue::new_iri("http://example.org/Animal".to_string()),
        ]];

        let handler = RdfHandler::new(RdfVariant::Turtle);
        let export_manager = ExportManager::default();
        let result = export_manager
            .export_to_string(&handler, Some(triples.into_iter()))
            .unwrap();

        // Turtle output should contain the triple
        assert!(
            result.contains("http://example.org/Cat")
                || result.contains("<http://example.org/Cat>")
        );
    }

    #[test]
    fn test_export_to_string_csv() {
        let rows = vec![
            vec![
                AnyDataValue::new_plain_string("Alice".to_string()),
                AnyDataValue::new_integer_from_i64(30),
            ],
            vec![
                AnyDataValue::new_plain_string("Bob".to_string()),
                AnyDataValue::new_integer_from_i64(25),
            ],
        ];

        let handler = DsvHandler::new(b',', 2);
        let export_manager = ExportManager::default();
        let result = export_manager
            .export_to_string(&handler, Some(rows.into_iter()))
            .unwrap();

        assert!(result.contains("Alice"));
        assert!(result.contains("Bob"));
        assert!(result.contains("30"));
        assert!(result.contains("25"));
    }

    #[test]
    fn test_export_to_string_with_literal() {
        let triples = vec![vec![
            AnyDataValue::new_iri("http://example.org/Thing".to_string()),
            AnyDataValue::new_iri("http://www.w3.org/2000/01/rdf-schema#label".to_string()),
            AnyDataValue::new_plain_string("A Thing".to_string()),
        ]];

        let handler = RdfHandler::new(RdfVariant::NTriples);
        let export_manager = ExportManager::default();
        let result = export_manager
            .export_to_string(&handler, Some(triples.into_iter()))
            .unwrap();

        assert!(result.contains("\"A Thing\""));
    }

    #[test]
    fn test_export_to_string_empty() {
        let triples: Vec<Vec<AnyDataValue>> = vec![];

        let handler = RdfHandler::new(RdfVariant::NTriples);
        let export_manager = ExportManager::default();
        let result = export_manager
            .export_to_string(&handler, Some(triples.into_iter()))
            .unwrap();

        assert!(result.is_empty());
    }
}
