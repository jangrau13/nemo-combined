//! Nemo API to call the reasoning engine and compute results
//!
//! # Examples
//! ```
//! # use std::fs::read_to_string;
//! # use assert_fs::TempDir;
//! # #[cfg(miri)]
//! # fn main() {}
//! # #[cfg(not(miri))]
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! use nemo::api::{load, reason, output_predicates};
//! std::env::set_current_dir("../resources/testcases/lcs-diff-computation/").unwrap();
//! let mut engine = load("run-lcs-10.rls".into()).await.unwrap();
//! // reasoning on the rule file
//! reason(&mut engine).await.unwrap();
//! // write the results to a temporary directory
//! let temp_dir = TempDir::new().unwrap();
//! let predicates = output_predicates(&engine);
//! // TODO: Write API disabled due to refactoring.
//! // write(temp_dir.to_str().unwrap().to_string(), &mut engine, predicates).unwrap();
//! # }
//! ```

use std::{collections::HashMap, fs::read_to_string, io::Cursor, path::PathBuf};

use crate::{
    error::{Error, ReadingError, report::ProgramReport},
    execution::{
        DefaultExecutionEngine, ExecutionEngine, execution_parameters::ExecutionParameters,
    },
    io::{ImportManager, formats::ImportHandler, resource_providers::ResourceProviders},
    rule_file::RuleFile,
    rule_model::{
        components::tag::Tag,
        pipeline::transformations::default::TransformationDefault,
        programs::{handle::ProgramHandle, program::Program},
    },
};
use nemo_physical::{datasources::table_providers::TableProvider, datavalues::AnyDataValue, resource::Resource};

/// Reasoning Engine exposed by the API
pub type Engine = DefaultExecutionEngine;

/// Load the given `file` and load the program from the file.
///
/// For details see [load_string]
pub async fn load(file: PathBuf) -> Result<Engine, Error> {
    let input = read_to_string(file.clone())
        .map_err(|err| ReadingError::from(err).with_resource(Resource::Path(file)))?;
    load_string(input).await
}

/// Parse a program in the given `input`-String and return an [Engine].
///
/// The program will be parsed and checked for unsupported features.
///
/// # Error
/// Returns an appropriate [Error] variant on parsing and feature check issues.
pub async fn load_string(input: String) -> Result<Engine, Error> {
    let parameters = ExecutionParameters::default();
    let file = RuleFile::new(input, String::default());

    Ok(ExecutionEngine::from_file(file, parameters)
        .await?
        .into_object())
}

/// Parse a program in the given `input`-string and return a [Program].
///
/// # Error
/// Returns a [ProgramReport] if parsing or validation fails.
pub fn load_program(input: String, label: String) -> Result<Program, ProgramReport> {
    let file = RuleFile::new(input, label);
    let parameters = ExecutionParameters::default();

    let handle = ProgramHandle::from_file(&file);
    let report = ProgramReport::new(file);

    let (program, report) = report.merge_program_parser_report(handle)?;
    let (program, report) = report.merge_validation_report(
        &program,
        program.transform(TransformationDefault::new(&parameters)),
    )?;

    report.result(program.materialize())
}

/// Validate the `input` and create a [ProgramReport] for error reporting
pub fn validate(input: String, label: String) -> ProgramReport {
    let file = RuleFile::new(input, label);
    let handle = ProgramHandle::from_file(&file);
    let report = ProgramReport::new(file);
    let parameters = ExecutionParameters::default();

    let (program, report) = match report.merge_program_parser_report(handle) {
        Ok(result) => result,
        Err(report) => return report,
    };

    let (_program, report) = match report.merge_validation_report(
        &program,
        program.transform(TransformationDefault::new(&parameters)),
    ) {
        Ok(result) => result,
        Err(report) => return report,
    };

    report
}

/// Executes the reasoning process of the [Engine].
///
/// # Note
/// If there are `@source` or `@import` directives in the
/// parsed rules, all relative paths are resolved with the current
/// working directory
pub async fn reason(engine: &mut Engine) -> Result<(), Error> {
    engine.execute().await
}

/// Get a [Vec] of all output predicates that are computed by the engine.
pub fn output_predicates(engine: &Engine) -> Vec<Tag> {
    engine
        .chase_program()
        .exports()
        .iter()
        .map(|export| export.predicate())
        .collect::<Vec<_>>()
}

// TODO: Disabled write API. This API is designed in a way that does not fit how Nemo controls exporting.
// One could take a list of export directives instead of a list of predicate names, and one could also
// have a method that works with the directives from the program.
//
// /// Writes all result [predicates][Identifier] in the vector `predicates` into the directory specified in `path`.
// pub fn write(path: String, engine: &mut Engine, predicates: Vec<Identifier>) -> Result<(), Error> {
//     let output_dir = PathBuf::from(path);
//     let export_manager = ExportManager::new()
//         .set_base_path(output_dir.clone())
//         .overwrite(true)
//         .compress(false);

//     let output_predicates = engine
//         .output_predicates()
//         .map(|export_spec| (export_spec.predicate().clone(), export_spec))
//         .collect::<HashMap<_, _>>();

//     for predicate in &predicates {
//         if let Some(arity) = engine.predicate_arity(predicate) {
//             export_manager.export_table(
//                 output_predicates
//                     .get(predicate)
//                     .expect("export spec should be present"),
//                 engine.predicate_rows(predicate)?,
//                 arity,
//             )?;
//         }
//     }

//     Ok(())
// }

/// Builder for creating an [Engine] with programmatic data loading.
///
/// This allows loading data directly from memory instead of using `@import` directives
/// in rule files. The builder pattern provides a fluent API for adding facts to predicates.
///
/// # Example with raw facts
/// ```ignore
/// use nemo::api::EngineBuilder;
/// use nemo_physical::datavalues::AnyDataValue;
///
/// let rules = r#"
///     subClassOf(?x, ?z) :- subClassOf(?x, ?y), subClassOf(?y, ?z) .
/// "#;
///
/// let mut engine = EngineBuilder::new(rules)
///     .add_facts("subClassOf", 2, vec![
///         vec![
///             AnyDataValue::new_iri("http://example.org/Cat".to_string()),
///             AnyDataValue::new_iri("http://example.org/Animal".to_string()),
///         ],
///     ])
///     .build()
///     .await?;
///
/// engine.execute().await?;
/// ```
///
/// # Example with RDF data
/// ```ignore
/// use nemo::api::EngineBuilder;
/// use nemo::io::formats::rdf::{RdfHandler, RdfVariant};
///
/// let rules = r#"
///     subClassOf(?x, ?z) :- triple(?x, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?y),
///                          triple(?y, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?z) .
/// "#;
///
/// let turtle = r#"
///     @prefix ex: <http://example.org/> .
///     @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
///     ex:Cat rdfs:subClassOf ex:Animal .
///     ex:Animal rdfs:subClassOf ex:LivingThing .
/// "#;
///
/// let mut engine = EngineBuilder::new(rules)
///     .add_data("triple", RdfHandler::new(RdfVariant::Turtle), turtle)?
///     .build()
///     .await?;
///
/// engine.execute().await?;
/// ```
pub struct EngineBuilder {
    rules: String,
    facts: HashMap<String, (usize, Vec<Vec<AnyDataValue>>)>,
    providers: HashMap<String, (usize, Box<dyn TableProvider>)>,
    parameters: ExecutionParameters,
}

impl std::fmt::Debug for EngineBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineBuilder")
            .field("rules", &self.rules)
            .field("facts", &self.facts)
            .field("providers", &format!("<{} providers>", self.providers.len()))
            .field("parameters", &self.parameters)
            .finish()
    }
}

impl EngineBuilder {
    /// Create a new [EngineBuilder] with the given rules.
    ///
    /// The rules should be valid Nemo syntax but typically without `@import` directives,
    /// since data will be loaded programmatically via [Self::add_facts] or [Self::add_data].
    pub fn new(rules: impl Into<String>) -> Self {
        Self {
            rules: rules.into(),
            facts: HashMap::new(),
            providers: HashMap::new(),
            parameters: ExecutionParameters::default(),
        }
    }

    /// Add facts for a predicate as raw data values.
    ///
    /// This is the programmatic equivalent of `@import predicate :- ...` in rule files.
    ///
    /// # Arguments
    /// * `predicate` - The name of the predicate
    /// * `arity` - The number of columns (must match the length of each row)
    /// * `rows` - The data rows, each containing `arity` [AnyDataValue]s
    ///
    /// # Example
    /// ```ignore
    /// builder.add_facts("triple", 3, vec![
    ///     vec![
    ///         AnyDataValue::new_iri("http://ex.org/subject".to_string()),
    ///         AnyDataValue::new_iri("http://ex.org/predicate".to_string()),
    ///         AnyDataValue::new_iri("http://ex.org/object".to_string()),
    ///     ],
    /// ])
    /// ```
    pub fn add_facts(
        mut self,
        predicate: impl Into<String>,
        arity: usize,
        rows: Vec<Vec<AnyDataValue>>,
    ) -> Self {
        self.facts.insert(predicate.into(), (arity, rows));
        self
    }

    /// Add data for a predicate using an [ImportHandler] and content string.
    ///
    /// This method allows loading data from formatted strings (RDF, CSV, etc.)
    /// using the same handlers that are used for file imports.
    ///
    /// # Arguments
    /// * `predicate` - The name of the predicate
    /// * `handler` - An import handler (e.g., [RdfHandler], [DsvHandler])
    /// * `content` - The content to parse (e.g., Turtle string, CSV data)
    ///
    /// # Example with Turtle
    /// ```ignore
    /// use nemo::io::formats::rdf::{RdfHandler, RdfVariant};
    ///
    /// let turtle = r#"
    ///     @prefix ex: <http://example.org/> .
    ///     ex:Cat rdfs:subClassOf ex:Animal .
    /// "#;
    ///
    /// builder.add_data("triple", RdfHandler::new(RdfVariant::Turtle), turtle)?
    /// ```
    ///
    /// # Example with CSV
    /// ```ignore
    /// use nemo::io::formats::dsv::DsvHandler;
    ///
    /// let csv = "Alice,30\nBob,25";
    /// builder.add_data("person", DsvHandler::new(b',', 2), csv)?
    /// ```
    pub fn add_data(
        mut self,
        predicate: impl Into<String>,
        handler: impl ImportHandler,
        content: impl AsRef<str>,
    ) -> Result<Self, Error> {
        let reader = Box::new(Cursor::new(content.as_ref().as_bytes().to_vec()));
        let provider = handler.reader(reader)?;
        let arity = provider.arity();
        self.providers.insert(predicate.into(), (arity, provider));
        Ok(self)
    }

    /// Set custom execution parameters.
    pub fn with_parameters(mut self, parameters: ExecutionParameters) -> Self {
        self.parameters = parameters;
        self
    }

    /// Build the [Engine].
    ///
    /// This parses the rules, validates them, and initializes the engine with the
    /// programmatically provided facts and data.
    ///
    /// # Error
    /// Returns an error if the rules are invalid or if initialization fails.
    pub async fn build(self) -> Result<Engine, Error> {
        let file = RuleFile::new(self.rules, "EngineBuilder".to_string());
        let handle = ProgramHandle::from_file(&file);
        let report = ProgramReport::new(file);

        let (program, report) = report.merge_program_parser_report(handle)?;
        let (program, report) = report.merge_validation_report(
            &program,
            program.transform(TransformationDefault::new(&self.parameters)),
        )?;

        let program = report.result(program.materialize())?;

        // Create an ImportManager with empty resource providers since we're loading data programmatically
        let import_manager = ImportManager::new(ResourceProviders::empty());
        let engine =
            ExecutionEngine::initialize_with_data(program, import_manager, self.facts, self.providers).await?;

        Ok(engine)
    }
}

#[cfg(test)]
mod test {
    use assert_fs::TempDir;

    use super::*;

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn reason() {
        std::env::set_current_dir("../resources/testcases/lcs-diff-computation/").unwrap();
        let mut engine = load("run-lcs-10.rls".into()).await.unwrap();
        super::reason(&mut engine).await.unwrap();

        // writing only the results where the predicates contain an "i"
        let results = output_predicates(&engine)
            .into_iter()
            .filter(|pred| pred.to_string().contains('i'))
            .collect::<Vec<_>>();

        assert_eq!(results.len(), 4);
        let _temp_dir = TempDir::new().unwrap();
        // Disabled:
        // write(temp_dir.to_str().unwrap().to_string(), &mut engine, results).unwrap();
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_engine_builder_with_rdf_data() {
        // Test transitive closure with programmatic RDF data
        let rules = r#"
            subClassOf(?x, ?z) :- subClassOf(?x, ?y), subClassOf(?y, ?z) .
        "#;

        // Cat -> Animal -> LivingThing
        let facts = vec![
            vec![
                AnyDataValue::new_iri("http://example.org/Cat".to_string()),
                AnyDataValue::new_iri("http://example.org/Animal".to_string()),
            ],
            vec![
                AnyDataValue::new_iri("http://example.org/Animal".to_string()),
                AnyDataValue::new_iri("http://example.org/LivingThing".to_string()),
            ],
        ];

        let mut engine = EngineBuilder::new(rules)
            .add_facts("subClassOf", 2, facts)
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Should derive Cat -> LivingThing
        let predicate = Tag::new("subClassOf".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .collect();

        // Should have 3 facts: Cat->Animal, Animal->LivingThing, Cat->LivingThing (derived)
        assert_eq!(rows.len(), 3);
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_engine_builder_with_export() {
        use crate::io::{
            ExportManager,
            formats::rdf::{RdfHandler, RdfVariant},
        };

        let rules = r#"
            subClassOf(?x, ?z) :- subClassOf(?x, ?y), subClassOf(?y, ?z) .
        "#;

        let facts = vec![
            vec![
                AnyDataValue::new_iri("http://example.org/Cat".to_string()),
                AnyDataValue::new_iri("http://example.org/Animal".to_string()),
            ],
            vec![
                AnyDataValue::new_iri("http://example.org/Animal".to_string()),
                AnyDataValue::new_iri("http://example.org/LivingThing".to_string()),
            ],
        ];

        let mut engine = EngineBuilder::new(rules)
            .add_facts("subClassOf", 2, facts)
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Export as N-Triples using a synthetic predicate
        // Note: subClassOf is binary, but for RDF export we need triples
        // This test verifies the export infrastructure works
        let predicate = Tag::new("subClassOf".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .map(|row| {
                // Convert binary relation to RDF triple
                vec![
                    row[0].clone(),
                    AnyDataValue::new_iri(
                        "http://www.w3.org/2000/01/rdf-schema#subClassOf".to_string(),
                    ),
                    row[1].clone(),
                ]
            })
            .collect();

        let handler = RdfHandler::new(RdfVariant::NTriples);
        let export_manager = ExportManager::default();
        let ntriples = export_manager
            .export_to_string(&handler, Some(rows.into_iter()))
            .unwrap();

        assert!(ntriples.contains("<http://example.org/Cat>"));
        assert!(ntriples.contains("<http://www.w3.org/2000/01/rdf-schema#subClassOf>"));
        assert!(ntriples.contains("<http://example.org/LivingThing>"));
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_engine_builder_with_turtle() {
        use crate::io::formats::rdf::{RdfHandler, RdfVariant};
        use nemo_physical::datavalues::DataValue;

        // Rules that derive transitive subClassOf from triple data
        let rules = r#"
            subClassOf(?x, ?z) :- triple(?x, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?y),
                                 triple(?y, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?z) .
        "#;

        // Turtle content with hierarchical data
        let turtle = r#"
            @prefix ex: <http://example.org/> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

            ex:Cat rdfs:subClassOf ex:Animal .
            ex:Animal rdfs:subClassOf ex:LivingThing .
        "#;

        let mut engine = EngineBuilder::new(rules)
            .add_data("triple", RdfHandler::new(RdfVariant::Turtle), turtle)
            .unwrap()
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Check that transitive closure was derived
        let predicate = Tag::new("subClassOf".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .collect();

        // Should have derived Cat -> LivingThing
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0][0].to_iri_unchecked(),
            "http://example.org/Cat"
        );
        assert_eq!(
            rows[0][1].to_iri_unchecked(),
            "http://example.org/LivingThing"
        );
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_engine_builder_with_ntriples() {
        use crate::io::formats::rdf::{RdfHandler, RdfVariant};

        let rules = r#"
            subClassOf(?x, ?z) :- triple(?x, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?y),
                                 triple(?y, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?z) .
        "#;

        // N-Triples content
        let ntriples = r#"<http://example.org/Cat> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://example.org/Animal> .
<http://example.org/Animal> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://example.org/LivingThing> ."#;

        let mut engine = EngineBuilder::new(rules)
            .add_data("triple", RdfHandler::new(RdfVariant::NTriples), ntriples)
            .unwrap()
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Check that transitive closure was derived
        let predicate = Tag::new("subClassOf".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .collect();

        // Should have derived Cat -> LivingThing
        assert_eq!(rows.len(), 1);
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_engine_builder_with_csv() {
        use crate::io::formats::dsv::DsvHandler;

        let rules = r#"
            older(?x) :- person(?x, ?age), ?age > 25 .
        "#;

        // CSV content
        let csv = "Alice,30\nBob,25\nCharlie,35";

        let mut engine = EngineBuilder::new(rules)
            .add_data("person", DsvHandler::new(b',', 2), csv)
            .unwrap()
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Check that Alice and Charlie are marked as older
        let predicate = Tag::new("older".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .collect();

        // Alice (30) and Charlie (35) are older than 25
        assert_eq!(rows.len(), 2);
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_rdf_input_to_rdf_output() {
        use crate::io::{
            ExportManager,
            formats::rdf::{RdfHandler, RdfVariant},
        };

        // Rules that derive transitive subClassOf from RDF triple data
        // Note: This only derives two-hop relations from the input triples.
        // For full transitive closure, we'd need a recursive rule.
        let rules = r#"
            subClassOf(?x, ?z) :- triple(?x, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?y),
                                 triple(?y, <http://www.w3.org/2000/01/rdf-schema#subClassOf>, ?z) .
        "#;

        // Input: Turtle content with hierarchical data
        let turtle_input = r#"
            @prefix ex: <http://example.org/> .
            @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

            ex:Cat rdfs:subClassOf ex:Mammal .
            ex:Mammal rdfs:subClassOf ex:Animal .
            ex:Animal rdfs:subClassOf ex:LivingThing .
            ex:Dog rdfs:subClassOf ex:Mammal .
        "#;

        let mut engine = EngineBuilder::new(rules)
            .add_data("triple", RdfHandler::new(RdfVariant::Turtle), turtle_input)
            .unwrap()
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Get derived results and convert to RDF triples
        let predicate = Tag::new("subClassOf".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .map(|row| {
                vec![
                    row[0].clone(),
                    AnyDataValue::new_iri(
                        "http://www.w3.org/2000/01/rdf-schema#subClassOf".to_string(),
                    ),
                    row[1].clone(),
                ]
            })
            .collect();

        // Export as N-Triples
        let handler = RdfHandler::new(RdfVariant::NTriples);
        let export_manager = ExportManager::default();
        let ntriples_output = export_manager
            .export_to_string(&handler, Some(rows.clone().into_iter()))
            .unwrap();

        // Verify derived facts are in the output
        // Two-hop derivations only (rule operates on triple predicate):
        //   Cat->Animal (Cat->Mammal + Mammal->Animal)
        //   Mammal->LivingThing (Mammal->Animal + Animal->LivingThing)
        //   Dog->Animal (Dog->Mammal + Mammal->Animal)
        assert!(ntriples_output.contains("<http://example.org/Cat>"));
        assert!(ntriples_output.contains("<http://example.org/Dog>"));
        assert!(ntriples_output.contains("<http://example.org/Animal>"));

        // Export as Turtle
        let turtle_handler = RdfHandler::new(RdfVariant::Turtle);
        let turtle_output = export_manager
            .export_to_string(&turtle_handler, Some(rows.into_iter()))
            .unwrap();

        // Turtle output should also contain our entities
        assert!(turtle_output.contains("example.org/Cat") || turtle_output.contains("Cat"));

        // Verify we derived the expected number of transitive facts
        // Two-hop derivations: Cat->Animal, Mammal->LivingThing, Dog->Animal
        let derived_count = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .count();
        assert_eq!(derived_count, 3);
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_csv_input_csv_output() {
        use crate::io::{
            ExportManager,
            formats::dsv::DsvHandler,
        };

        // Rules that compute total price from items
        let rules = r#"
            total(?item, ?total) :- item(?item, ?price, ?qty), ?total = ?price * ?qty .
        "#;

        // CSV input: item, price, quantity
        let csv_input = "Apple,2,10\nBanana,1,20\nOrange,3,5";

        let mut engine = EngineBuilder::new(rules)
            .add_data("item", DsvHandler::new(b',', 3), csv_input)
            .unwrap()
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Get results
        let predicate = Tag::new("total".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .collect();

        // Should have 3 totals
        assert_eq!(rows.len(), 3);

        // Export as CSV
        let handler = DsvHandler::new(b',', 2);
        let export_manager = ExportManager::default();
        let csv_output = export_manager
            .export_to_string(&handler, Some(rows.into_iter()))
            .unwrap();

        // Verify the output contains our items and totals
        // Apple: 2 * 10 = 20
        // Banana: 1 * 20 = 20
        // Orange: 3 * 5 = 15
        assert!(csv_output.contains("Apple") || csv_output.contains("apple"));
        assert!(csv_output.contains("20"));
        assert!(csv_output.contains("15"));
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_mixed_formats_input() {
        use crate::io::formats::{
            dsv::DsvHandler,
            rdf::{RdfHandler, RdfVariant},
        };

        // Rules that combine RDF and CSV data
        let rules = r#"
            richPerson(?name) :-
                person(?iri, ?name),
                triple(?iri, <http://example.org/netWorth>, ?worth),
                ?worth > 1000000 .
        "#;

        // CSV input for person mapping
        let csv_input = "http://example.org/Alice,Alice\nhttp://example.org/Bob,Bob\nhttp://example.org/Charlie,Charlie";

        // Turtle input for wealth data
        let turtle_input = r#"
            @prefix ex: <http://example.org/> .
            ex:Alice ex:netWorth 5000000 .
            ex:Bob ex:netWorth 50000 .
            ex:Charlie ex:netWorth 2000000 .
        "#;

        let mut engine = EngineBuilder::new(rules)
            .add_data("person", DsvHandler::new(b',', 2), csv_input)
            .unwrap()
            .add_data("triple", RdfHandler::new(RdfVariant::Turtle), turtle_input)
            .unwrap()
            .build()
            .await
            .unwrap();

        engine.execute().await.unwrap();

        // Get rich people
        let predicate = Tag::new("richPerson".to_string());
        let rows: Vec<_> = engine
            .predicate_rows(&predicate)
            .await
            .unwrap()
            .unwrap()
            .collect();

        // Alice (5M) and Charlie (2M) are rich, Bob (50K) is not
        assert_eq!(rows.len(), 2);
    }
}
