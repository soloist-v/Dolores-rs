//! Procedural macro for `#[derive(TemplateRender)]`.
//!
//! Generates `get_field`, `render`, and `render_all` methods on a struct,
//! driven by the struct's named fields. Each field is exposed under its
//! identifier name as a `${field}` placeholder in the rendered template,
//! unless it is marked `#[template_skip]`.
//!
//! ## Field rendering
//!
//! By default, each field is rendered with `{:?}` (Debug). Fields whose
//! type is `PathBuf` automatically use `{}` (Display), since `PathBuf`
//! is the dominant use case in config templating. Other fields that
//! have a `Display` impl but no meaningful `Debug` output can opt in
//! with `#[template(as_display)]`.
//!
//! If a field's type implements neither `Debug` (default) nor `Display`
//! (with the opt-in attribute), the generated code will fail to compile
//! at the format-site with a normal `Display`/`Debug` trait error that
//! points back to the field.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{quote, quote_spanned};
use syn::{
    Attribute, Data, DeriveInput, Field, Fields, Lit, LitStr, Meta, Path, Type, TypePath,
    parse_macro_input, spanned::Spanned,
};

/// Derive `TemplateRender` on a struct.
///
/// Generates:
/// - `fn get_field(&self, field: &str) -> Option<String>`
/// - `fn render(&self, text: &str) -> anyhow::Result<String>`
/// - `fn render_all<'a>(&self, texts: impl Iterator<Item = &'a String>) -> anyhow::Result<Vec<String>>`
///
/// ## Field attributes
///
/// - `#[template_skip]` — exclude the field from template resolution.
/// - `#[template(as_display)]` — render with `{}` instead of the default `{:?}`.
#[proc_macro_derive(TemplateRender, attributes(template, template_skip))]
pub fn derive_template_render(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let data = match &input.data {
        Data::Struct(data) => data,
        _ => {
            return syn::Error::new_spanned(
                &input,
                "TemplateRender can only be derived for structs",
            )
            .to_compile_error()
            .into();
        }
    };

    let fields = match &data.fields {
        Fields::Named(named) => &named.named,
        _ => {
            return syn::Error::new_spanned(
                &input,
                "TemplateRender requires named fields (use `struct S { ... }`)",
            )
            .to_compile_error()
            .into();
        }
    };

    let field_arms = match collect_field_arms(fields) {
        Ok(arms) => arms,
        Err(err) => return err.to_compile_error().into(),
    };

    let expanded = quote! {
        impl #impl_generics #name #ty_generics #where_clause {
            /// Resolve a template field name to its rendered string value.
            /// Returns `None` for unknown / skipped fields so the caller
            /// can leave the original placeholder untouched.
            pub fn get_field(&self, field: &str) -> Option<String> {
                match field {
                    #(#field_arms,)*
                    _ => None,
                }
            }

            /// Render a single template string.
            /// Unknown `${...}` placeholders are preserved verbatim.
            pub fn render(&self, text: &str) -> ::anyhow::Result<String> {
                use ::std::sync::OnceLock;
                static TEMPLATE_RE: OnceLock<::regex::Regex> = OnceLock::new();
                let re = TEMPLATE_RE
                    .get_or_init(|| ::regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)}").unwrap());
                let mut rendered = String::with_capacity(text.len());
                let mut last = 0;
                for caps in re.captures_iter(text) {
                    let whole = caps.get(0).unwrap();
                    let name = caps.get(1).unwrap().as_str();
                    rendered.push_str(&text[last..whole.start()]);
                    match self.get_field(name) {
                        Some(value) => rendered.push_str(&value),
                        None => rendered.push_str(whole.as_str()),
                    }
                    last = whole.end();
                }
                rendered.push_str(&text[last..]);
                Ok(rendered)
            }

            /// Render a batch of template strings. Short-circuits on
            /// the first error.
            pub fn render_all<'a>(
                &self,
                texts: impl ::std::iter::Iterator<Item = &'a String>,
            ) -> ::anyhow::Result<Vec<String>> {
                let mut result = Vec::with_capacity(texts.size_hint().0);
                for text in texts {
                    result.push(self.render(text.as_str())?);
                }
                Ok(result)
            }
        }
    };

    expanded.into()
}

#[derive(Default)]
struct FieldAttr {
    skip: bool,
    as_display: bool,
}

fn parse_field_attrs(attrs: &[Attribute]) -> syn::Result<FieldAttr> {
    let mut out = FieldAttr::default();
    for attr in attrs {
        // Accept both `#[template(skip)]` (inside #[template(...)]) and
        // the standalone `#[template_skip]` shorthand.
        if attr.path().is_ident("template_skip") {
            out.skip = true;
            continue;
        }
        if !attr.path().is_ident("template") {
            continue;
        }
        let list = attr.meta.require_list()?;
        for nested in list.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        )? {
            match nested {
                Meta::Path(path) if path.is_ident("skip") => out.skip = true,
                Meta::Path(path) if path.is_ident("as_display") => out.as_display = true,
                Meta::NameValue(nv) if nv.path.is_ident("as_display") => {
                    let lit = match &nv.value {
                        syn::Expr::Lit(syn::ExprLit {
                            lit: Lit::Bool(b), ..
                        }) => b.value,
                        _ => {
                            return Err(syn::Error::new_spanned(
                                &nv.value,
                                "`as_display` requires a boolean literal",
                            ));
                        }
                    };
                    out.as_display = lit;
                }
                Meta::NameValue(nv) if nv.path.is_ident("rename") => {
                    let _lit: LitStr = syn::parse2(quote! { #nv.value })?;
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "expected `skip`, `as_display` (or `as_display = true|false`), or `rename = \"name\"`",
                    ));
                }
            }
        }
    }
    Ok(out)
}

fn collect_field_arms(
    fields: &syn::punctuated::Punctuated<Field, syn::token::Comma>,
) -> syn::Result<Vec<TokenStream2>> {
    let mut arms = Vec::with_capacity(fields.len());
    for field in fields {
        let attrs = parse_field_attrs(&field.attrs)?;
        if attrs.skip {
            continue;
        }
        let field_name = field
            .ident
            .as_ref()
            .ok_or_else(|| syn::Error::new_spanned(field, "field must have a name"))?;
        let literal_name = field_name.to_string();

        let use_display = attrs.as_display || is_path_buf(&field.ty);
        let format_str = if use_display { "{}" } else { "{:?}" };
        let accessor = if is_path_buf(&field.ty) {
            quote! { (&self.#field_name).display() }
        } else {
            quote! { &self.#field_name }
        };

        // Pointing the format! call at the field's span makes compile
        // errors (missing Display/Debug impl) locate back to the field
        // declaration in the user's source.
        let arm = quote_spanned!(field.span() =>
            #literal_name => Some(::std::format!(#format_str, #accessor))
        );
        arms.push(arm);
    }
    Ok(arms)
}

fn is_path_buf(ty: &Type) -> bool {
    let Type::Path(TypePath { path, .. }) = ty else {
        return false;
    };
    path_is_ident(path, "PathBuf")
}

fn path_is_ident(path: &Path, ident: &str) -> bool {
    path.segments
        .last()
        .map(|seg| seg.ident == ident)
        .unwrap_or(false)
}
