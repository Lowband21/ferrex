//! A finite Python-like builder parser. No Python, SQL, attribute access, imports,
//! variables, interpolation, or arbitrary function execution is supported.
use super::*;
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    String(String),
    Number(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Eq,
}
fn tokenize(input: &str) -> Result<Vec<Token>, QueryValidationError> {
    if input.len() > 32768 {
        return Err(invalid("Builder exceeds 32768 bytes"));
    }
    let mut chars = input.chars().peekable();
    let mut tokens = vec![];
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let token = match c {
            '(' => Token::LParen,
            ')' => Token::RParen,
            '[' => Token::LBracket,
            ']' => Token::RBracket,
            ',' => Token::Comma,
            '=' => Token::Eq,
            '\'' | '"' => {
                let mut value = String::new();
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == c {
                        closed = true;
                        break;
                    }
                    if next == '\\' {
                        match chars.next() {
                            Some('\\') => value.push('\\'),
                            Some('\'') => value.push('\''),
                            Some('"') => value.push('"'),
                            _ => {
                                return Err(invalid(
                                    "Unsupported string escape",
                                ));
                            }
                        }
                    } else {
                        value.push(next);
                    }
                }
                if !closed {
                    return Err(invalid("Unclosed string"));
                }
                Token::String(value)
            }
            c if c.is_ascii_digit() || c == '-' => {
                let mut value = c.to_string();
                while chars
                    .peek()
                    .is_some_and(|c| c.is_ascii_digit() || *c == '.')
                {
                    value.push(chars.next().unwrap());
                }
                Token::Number(value)
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let mut word = c.to_string();
                while chars
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                {
                    word.push(chars.next().unwrap());
                }
                Token::Word(word)
            }
            _ => return Err(invalid("Unsupported builder token")),
        };
        tokens.push(token);
        if tokens.len() > 4096 {
            return Err(invalid("Builder has too many tokens"));
        }
    }
    Ok(tokens)
}
type ResolveName<'a> =
    dyn FnMut(QueryEntityKind, &str) -> Result<i64, QueryValidationError> + 'a;

struct Parser<'a> {
    resolve: Option<&'a mut ResolveName<'a>>,
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}
impl Parser<'_> {
    fn take(&mut self) -> Result<Token, QueryValidationError> {
        let t = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or_else(|| invalid("Unexpected end of builder"))?;
        self.at += 1;
        Ok(t)
    }
    fn eat(&mut self, t: &Token) -> bool {
        if self.tokens.get(self.at) == Some(t) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: Token) -> Result<(), QueryValidationError> {
        if self.eat(&t) {
            Ok(())
        } else {
            Err(invalid("Unexpected builder token"))
        }
    }
    fn word(&mut self, w: &str) -> bool {
        self.eat(&Token::Word(w.into()))
    }
    fn text(&mut self) -> Result<String, QueryValidationError> {
        match self.take()? {
            Token::String(s) | Token::Word(s) => Ok(s),
            _ => Err(invalid("Expected field or string")),
        }
    }
    fn value(&mut self) -> Result<QueryValue, QueryValidationError> {
        match self.take()? {
            Token::String(s) => Ok(QueryValue::Text(s)),
            Token::Number(s) => {
                if s.contains('.') {
                    s.parse::<f64>()
                        .map(QueryValue::Number)
                        .map_err(|_| invalid("Invalid numeric value"))
                } else {
                    s.parse::<i64>()
                        .map(QueryValue::Integer)
                        .map_err(|_| invalid("Invalid integer"))
                }
            }
            Token::Word(s) if s == "True" || s == "true" => {
                Ok(QueryValue::Boolean(true))
            }
            Token::Word(s) if s == "False" || s == "false" => {
                Ok(QueryValue::Boolean(false))
            }
            _ => Err(invalid("Expected literal value")),
        }
    }
    fn entity(
        &mut self,
        kind: QueryEntityKind,
        value: QueryValue,
    ) -> Result<i64, QueryValidationError> {
        match (&mut self.resolve, value) {
            (None, QueryValue::Integer(id)) => Ok(id),
            (None, _) => Err(invalid("Expected a resolved numeric identity")),
            (Some(resolve), QueryValue::Text(name))
                if (2..=120).contains(&name.trim().len()) =>
            {
                resolve(kind, name.trim())
            }
            (Some(_), _) => {
                Err(invalid("Supply an entity name in quotes, never an ID"))
            }
        }
    }
    fn typed_value(
        &mut self,
        field: QueryField,
    ) -> Result<QueryValue, QueryValidationError> {
        let v = self.value()?;
        let identity = match field {
            QueryField::ProductionCompanyId => {
                Some(QueryEntityKind::ProductionCompany)
            }
            QueryField::CollectionId => Some(QueryEntityKind::Collection),
            QueryField::KeywordId => Some(QueryEntityKind::Keyword),
            QueryField::NetworkId => Some(QueryEntityKind::Network),
            _ => None,
        };
        if let Some(kind) = identity {
            return self.entity(kind, v).map(QueryValue::Integer);
        }
        Ok(match (field, v) {
            (
                QueryField::ReleaseDate
                | QueryField::FirstAirDate
                | QueryField::LastAirDate,
                QueryValue::Text(s),
            ) => QueryValue::Date(s),
            (_, v) => v,
        })
    }
    fn expression(&mut self) -> Result<QueryExpression, QueryValidationError> {
        self.depth += 1;
        if self.depth > 32 {
            return Err(invalid("Builder nesting exceeds limit"));
        }
        let result = self.or();
        self.depth -= 1;
        result
    }
    fn or(&mut self) -> Result<QueryExpression, QueryValidationError> {
        let mut e = self.and()?;
        while self.word("or") {
            e = QueryExpression::Any {
                expressions: vec![e, self.and()?],
            };
        }
        Ok(e)
    }
    fn and(&mut self) -> Result<QueryExpression, QueryValidationError> {
        let mut e = self.unary()?;
        while self.word("and") {
            e = QueryExpression::All {
                expressions: vec![e, self.unary()?],
            };
        }
        Ok(e)
    }
    fn unary(&mut self) -> Result<QueryExpression, QueryValidationError> {
        if self.word("not") {
            self.depth += 1;
            if self.depth > 32 {
                return Err(invalid("Builder nesting exceeds limit"));
            }
            let e = self.unary()?;
            self.depth -= 1;
            return Ok(QueryExpression::Not {
                expression: Box::new(e),
            });
        }
        if self.eat(&Token::LParen) {
            let e = self.expression()?;
            self.expect(Token::RParen)?;
            return Ok(e);
        }
        self.call()
    }
    fn call(&mut self) -> Result<QueryExpression, QueryValidationError> {
        let name = self.text()?;
        self.expect(Token::LParen)?;
        let expression = match name.as_str() {
            "all" | "any" | "and" | "or" => {
                let mut expressions = vec![self.expression()?];
                while self.eat(&Token::Comma) {
                    expressions.push(self.expression()?);
                }
                if matches!(name.as_str(), "all" | "and") {
                    QueryExpression::All { expressions }
                } else {
                    QueryExpression::Any { expressions }
                }
            }
            "where" => self.expression()?,
            "eq" | "one_of" | "between" | "contains" => {
                let field = QueryField::from_name(&self.text()?)?;
                self.expect(Token::Comma)?;
                let predicate = match name.as_str() {
                    "eq" => QueryPredicate::Equal {
                        field,
                        value: self.typed_value(field)?,
                    },
                    "one_of" => {
                        self.expect(Token::LBracket)?;
                        let mut values = vec![self.typed_value(field)?];
                        while self.eat(&Token::Comma) {
                            values.push(self.typed_value(field)?);
                        }
                        self.expect(Token::RBracket)?;
                        QueryPredicate::In { field, values }
                    }
                    "between" => {
                        let min = self.typed_value(field)?;
                        self.expect(Token::Comma)?;
                        let max = self.typed_value(field)?;
                        QueryPredicate::Between { field, min, max }
                    }
                    _ => {
                        let text = match self.value()? {
                            QueryValue::Text(s) => s,
                            _ => {
                                return Err(invalid(
                                    "Contains requires a string",
                                ));
                            }
                        };
                        QueryPredicate::Contains { field, text }
                    }
                };
                QueryExpression::Predicate { predicate }
            }
            "credit" => {
                let mut person_id = None;
                let mut kind = None;
                let mut job = None;
                let mut department = None;
                let mut scopes = vec![];
                let mut seen = BTreeSet::new();
                loop {
                    let key = self.text()?;
                    if !seen.insert(key.clone()) {
                        return Err(invalid("Repeated credit argument"));
                    }
                    self.expect(Token::Eq)?;
                    match key.as_str() {
                        "person" | "person_id" => {
                            if person_id.is_some() {
                                return Err(invalid(
                                    "Repeated person identity",
                                ));
                            }
                            let person = self.value()?;
                            person_id = Some(
                                self.entity(QueryEntityKind::Person, person)?,
                            );
                        }
                        "kind" => {
                            kind = Some(
                                serde_json::from_value(
                                    serde_json::Value::String(self.text()?),
                                )
                                .map_err(|_| invalid("Invalid credit kind"))?,
                            );
                        }
                        "job" => job = Some(self.text()?),
                        "department" => department = Some(self.text()?),
                        "scope" => {
                            scopes.push(
                                serde_json::from_value(
                                    serde_json::Value::String(self.text()?),
                                )
                                .map_err(|_| invalid("Invalid credit scope"))?,
                            );
                        }
                        _ => {
                            return Err(invalid("Unsupported credit argument"));
                        }
                    }
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                }
                QueryExpression::Predicate {
                    predicate: QueryPredicate::Credit {
                        credit: CreditPredicate {
                            person_id: person_id.ok_or_else(|| {
                                invalid("Credit requires person identity")
                            })?,
                            kind: kind.ok_or_else(|| {
                                invalid("Credit requires kind")
                            })?,
                            job,
                            department,
                            scopes,
                        },
                    },
                }
            }
            "era" | "premiered" => {
                let mut year = || match self.value()? {
                    QueryValue::Integer(y) if (1..=9999).contains(&y) => {
                        Ok(y as i32)
                    }
                    _ => Err(invalid("Invalid era year")),
                };
                let start = year()?;
                self.expect(Token::Comma)?;
                let end = match self.value()? {
                    QueryValue::Integer(y) if (1..=9999).contains(&y) => {
                        y as i32
                    }
                    _ => return Err(invalid("Invalid era year")),
                };
                if start > end {
                    return Err(invalid("Reversed era"));
                }
                if name == "era" {
                    era_expression(start, end)
                } else {
                    QueryExpression::Predicate {
                        predicate: QueryPredicate::Between {
                            field: QueryField::FirstAirDate,
                            min: QueryValue::Date(format!("{start:04}-01-01")),
                            max: QueryValue::Date(format!("{end:04}-12-31")),
                        },
                    }
                }
            }
            _ => return Err(invalid("Unsupported builder function")),
        };
        self.expect(Token::RParen)?;
        Ok(expression)
    }
}
/// Compile expressions such as `credit(person=525, kind="crew", job="Director")
/// or (credit(person=19292, kind="cast") and between("release_year", 1990, 2000))`.
pub fn compile_builder(
    input: &str,
) -> Result<QueryExpression, QueryValidationError> {
    compile(input, None)
}

/// The same finite query language for an untrusted author. All entity literals
/// must be names. Only the caller's scoped resolver can supply an ID.
pub fn compile_named_builder(
    input: &str,
    mut resolve: impl FnMut(
        QueryEntityKind,
        &str,
    ) -> Result<i64, QueryValidationError>,
) -> Result<QueryExpression, QueryValidationError> {
    compile(input, Some(&mut resolve))
}

fn compile<'a>(
    input: &str,
    resolve: Option<&'a mut ResolveName<'a>>,
) -> Result<QueryExpression, QueryValidationError> {
    let mut p = Parser {
        resolve,
        tokens: tokenize(input)?,
        at: 0,
        depth: 0,
    };
    let expression = p.expression()?;
    if p.at != p.tokens.len() {
        return Err(invalid("Trailing builder tokens"));
    }
    expression.validate()?;
    Ok(expression)
}
