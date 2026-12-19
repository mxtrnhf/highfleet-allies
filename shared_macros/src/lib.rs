//! Declarative `HfSettingsManifest` derive macro for MOD SETTINGS manifests.

use proc_macro::TokenStream;
use proc_macro2::{Literal, Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    parse_macro_input, punctuated::Punctuated, Data, DeriveInput, Expr, Fields, Ident, Lit, LitStr,
    Meta, Token,
};

#[proc_macro_derive(HfSettingsManifest, attributes(settings, setting))]
pub fn derive_settings_manifest(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[derive(Default)]
struct StructAttrs {
    id: Option<String>,
    name: Option<String>,
    config: Option<String>,
    root: Option<Expr>,
    entries: Option<Ident>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Toggle,
    Keybind,
    Number,
    NumberList,
    Enum,
    Group,
}

struct FieldSpec {
    ident: Ident,
    ty: syn::Type,
    kind: Kind,
    key: String,
    label: String,
    default_text: String,
    default_bool: bool,
    restart: bool,
    apply: Option<Expr>,
    legacy: Option<String>,
    choices: Vec<String>,
    max_len: u32,
    max_items: u32,
    allowed: u32,
    min: Expr,
    max: Expr,
    probe: Option<Expr>,
    table: Option<Expr>,
}

fn expand(input: DeriveInput) -> syn::Result<TokenStream2> {
    let attrs = parse_struct_attrs(&input.attrs)?;
    let field_defs = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            _ => {
                return Err(syn::Error::new_spanned(
                    &input,
                    "HfSettingsManifest needs named fields",
                ))
            }
        },
        _ => {
            return Err(syn::Error::new_spanned(
                &input,
                "HfSettingsManifest can only derive on structs",
            ))
        }
    };
    let mut specs = Vec::new();
    for field in field_defs {
        if let Some(spec) = parse_field(field)? {
            specs.push(spec);
        }
    }
    let mut seen_keys = std::collections::HashSet::new();
    let mut seen_consts = std::collections::HashSet::new();
    for spec in &specs {
        if spec.kind != Kind::Group && !seen_keys.insert(spec.key.clone()) {
            return Err(syn::Error::new_spanned(
                &spec.ident,
                format!("duplicate setting key {:?}", spec.key),
            ));
        }
        let upper_field = upper_name(&spec.ident);
        if !seen_consts.insert(upper_field) {
            return Err(syn::Error::new_spanned(
                &spec.ident,
                "setting field names collide after identifier normalization",
            ));
        }
    }
    let struct_ident = &input.ident;
    let declarations = emit_declarations(struct_ident, &specs);
    let (entry_list, entry_count) = emit_entries(struct_ident, &specs);
    let provider_mode = attrs.id.is_some();
    let apply_helper = emit_apply_helper(struct_ident, &specs, provider_mode)?;
    let verify = emit_verify(struct_ident, &specs, &attrs.root, &input, provider_mode)?;

    if attrs.id.is_some() {
        let id = required_attr(&attrs.id, "id", &input)?;
        let name = required_attr(&attrs.name, "name", &input)?;
        let config = required_attr(&attrs.config, "config", &input)?;
        let config_text = attrs.config.as_ref().expect("config checked above");
        let config_lit = LitStr::new(config_text, Span::call_site());
        let upper = upper_name(struct_ident);
        let lower = lower_name(struct_ident);
        let id_const = format_ident!("__HF_{}_ID", upper);
        let name_const = format_ident!("__HF_{}_NAME", upper);
        let config_const = format_ident!("__HF_{}_CONFIG", upper);
        let entries_ident = format_ident!("__HF_{}_ENTRIES", upper);
        let provider_ident = format_ident!("__HF_{}_PROVIDER", upper);
        let apply_ident = format_ident!("__hf_settings_apply_{}", lower);
        let export_ident = format_ident!("hf_settings_provider_v5");
        Ok(quote! {
            #declarations
            const #id_const: &'static ::std::ffi::CStr = unsafe {
                ::std::ffi::CStr::from_bytes_with_nul_unchecked(#id)
            };
            const #name_const: &'static ::std::ffi::CStr = unsafe {
                ::std::ffi::CStr::from_bytes_with_nul_unchecked(#name)
            };
            const #config_const: &'static ::std::ffi::CStr = unsafe {
                ::std::ffi::CStr::from_bytes_with_nul_unchecked(#config)
            };
            pub(crate) const SETTINGS_CONFIG_PATH: &str = #config_lit;
            static #entries_ident: ::hf_mod_support::settings::StaticEntries<#entry_count> =
                ::hf_mod_support::settings::StaticEntries([#(#entry_list),*]);
            static #provider_ident: ::hf_mod_support::settings::StaticProvider =
                ::hf_mod_support::settings::StaticProvider::new(
                    ::hf_mod_support::settings::ProviderV5 {
                        abi_version: ::hf_mod_support::settings::ABI_VERSION,
                        struct_size: ::std::mem::size_of::<::hf_mod_support::settings::ProviderV5>() as u32,
                        id: #id_const.as_ptr(),
                        name: #name_const.as_ptr(),
                        config_path: #config_const.as_ptr(),
                        entries: #entries_ident.0.as_ptr(),
                        entry_count: #entries_ident.0.len(),
                        apply: Some(#apply_ident),
                    },
                );
            #[doc(hidden)]
            #[no_mangle]
            pub extern "C" fn #export_ident() -> *const ::hf_mod_support::settings::ProviderV5 {
                &#provider_ident.0
            }
            #apply_helper
            #verify
        })
    } else {
        let entries_ident = attrs.entries.clone().ok_or_else(|| {
            syn::Error::new_spanned(
                &input,
                "settings struct needs id/name/config or entries = TABLE",
            )
        })?;
        Ok(quote! {
            #declarations
            pub(crate) static #entries_ident: ::hf_mod_support::settings::StaticEntries<#entry_count> =
                ::hf_mod_support::settings::StaticEntries([#(#entry_list),*]);
            #apply_helper
            #verify
        })
    }
}

fn upper_name(ident: &Ident) -> String {
    ident.to_string().trim_start_matches("r#").to_uppercase()
}

fn lower_name(ident: &Ident) -> String {
    ident.to_string().trim_start_matches("r#").to_lowercase()
}

fn field_const_names(
    struct_ident: &Ident,
    field: &Ident,
) -> (String, String, String, String, String) {
    let s = upper_name(struct_ident);
    let f = upper_name(field);
    (
        format!("__HF_{s}_LABEL_{f}"),
        format!("__HF_{s}_KEY_{f}"),
        format!("__HF_{s}_DEFAULT_{f}"),
        format!("__HF_{s}_CHOICES_{f}"),
        format!("__HF_{s}_LEGACY_{f}"),
    )
}

fn required_attr(
    value: &Option<String>,
    name: &str,
    input: &DeriveInput,
) -> syn::Result<TokenStream2> {
    let text = value.as_ref().ok_or_else(|| {
        syn::Error::new_spanned(
            &input.ident,
            format!("missing #[settings({name} = \"...\")]"),
        )
    })?;
    let bytes = Literal::byte_string(format!("{text}\0").as_bytes());
    Ok(quote! { #bytes })
}

fn parse_struct_attrs(attrs: &[syn::Attribute]) -> syn::Result<StructAttrs> {
    let mut parsed = StructAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("settings") {
            continue;
        }
        let metas = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
        for meta in metas {
            let Meta::NameValue(item) = meta else {
                return Err(syn::Error::new_spanned(meta, "expected key = value"));
            };
            if item.path.is_ident("id") {
                if parsed.id.is_some() {
                    return Err(syn::Error::new_spanned(&item.path, "duplicate settings id"));
                }
                let value = expr_string(&item.value)?;
                ensure_no_nul(&value, "id", &item.path)?;
                parsed.id = Some(value);
            } else if item.path.is_ident("name") {
                if parsed.name.is_some() {
                    return Err(syn::Error::new_spanned(
                        &item.path,
                        "duplicate settings name",
                    ));
                }
                let value = expr_string(&item.value)?;
                ensure_no_nul(&value, "name", &item.path)?;
                parsed.name = Some(value);
            } else if item.path.is_ident("config") {
                if parsed.config.is_some() {
                    return Err(syn::Error::new_spanned(
                        &item.path,
                        "duplicate settings config",
                    ));
                }
                let value = expr_string(&item.value)?;
                ensure_no_nul(&value, "config", &item.path)?;
                parsed.config = Some(value);
            } else if item.path.is_ident("root") {
                if parsed.root.is_some() {
                    return Err(syn::Error::new_spanned(
                        &item.path,
                        "duplicate settings root",
                    ));
                }
                parsed.root = Some(item.value);
            } else if item.path.is_ident("entries") {
                if parsed.entries.is_some() {
                    return Err(syn::Error::new_spanned(
                        &item.path,
                        "duplicate settings entries",
                    ));
                }
                parsed.entries = Some(expr_ident(&item.value)?);
            } else {
                return Err(syn::Error::new_spanned(
                    item.path,
                    "unknown settings attribute",
                ));
            }
        }
    }
    Ok(parsed)
}

fn parse_field(field: &syn::Field) -> syn::Result<Option<FieldSpec>> {
    let Some(attr) = field
        .attrs
        .iter()
        .find(|attr| attr.path().is_ident("setting"))
    else {
        return Ok(None);
    };
    let ident = field
        .ident
        .clone()
        .ok_or_else(|| syn::Error::new_spanned(field, "named field required"))?;
    let metas = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
    let mut kind = None;
    let mut key = ident.to_string();
    let mut label = None;
    let mut default_text = None;
    let mut default_bool = false;
    let mut restart = false;
    let mut apply = None;
    let mut legacy = None;
    let mut choices = Vec::new();
    let mut max_len = 0u32;
    let mut max_items = 0u32;
    let mut allowed = 0u32;
    let mut min = None;
    let mut max = None;
    let mut probe = None;
    let mut table = None;
    for meta in metas {
        match meta {
            Meta::Path(path) => {
                if path.is_ident("toggle") {
                    set_kind(&mut kind, Kind::Toggle, &path)?;
                } else if path.is_ident("keybind") {
                    set_kind(&mut kind, Kind::Keybind, &path)?;
                } else if path.is_ident("number") {
                    set_kind(&mut kind, Kind::Number, &path)?;
                } else if path.is_ident("number_list") {
                    set_kind(&mut kind, Kind::NumberList, &path)?;
                } else if path.is_ident("choice") {
                    set_kind(&mut kind, Kind::Enum, &path)?;
                } else if path.is_ident("group") {
                    set_kind(&mut kind, Kind::Group, &path)?;
                } else if path.is_ident("restart") {
                    restart = true;
                } else if path.is_ident("digits") {
                    allowed |= 1;
                } else if path.is_ident("dot") {
                    allowed |= 1 << 1;
                } else if path.is_ident("comma") {
                    allowed |= 1 << 2;
                } else if path.is_ident("minus") {
                    allowed |= 1 << 3;
                } else {
                    return Err(syn::Error::new_spanned(path, "unknown setting flag"));
                }
            }
            Meta::NameValue(item) => {
                if item.path.is_ident("key") {
                    key = expr_string(&item.value)?;
                } else if item.path.is_ident("label") {
                    label = Some(expr_string(&item.value)?);
                } else if item.path.is_ident("default") {
                    default_text = Some(expr_default(&item.value)?);
                } else if item.path.is_ident("legacy") {
                    legacy = Some(expr_string(&item.value)?);
                } else if item.path.is_ident("choices") {
                    choices = expr_string(&item.value)?
                        .split(';')
                        .map(str::trim)
                        .filter(|choice| !choice.is_empty())
                        .map(str::to_owned)
                        .collect();
                } else if item.path.is_ident("apply") {
                    apply = Some(item.value);
                } else if item.path.is_ident("max_len") {
                    max_len = expr_u32(&item.value)?;
                } else if item.path.is_ident("max_items") {
                    max_items = expr_u32(&item.value)?;
                } else if item.path.is_ident("min") {
                    min = Some(item.value);
                } else if item.path.is_ident("max") {
                    max = Some(item.value);
                } else if item.path.is_ident("probe") {
                    probe = Some(item.value);
                } else if item.path.is_ident("table") {
                    table = Some(item.value);
                } else {
                    return Err(syn::Error::new_spanned(
                        item.path,
                        "unknown setting attribute",
                    ));
                }
            }
            other => return Err(syn::Error::new_spanned(other, "unsupported setting meta")),
        }
    }
    let kind = kind.ok_or_else(|| syn::Error::new_spanned(attr, "setting kind missing"))?;
    let label = label.ok_or_else(|| syn::Error::new_spanned(attr, "setting label missing"))?;
    if kind == Kind::Toggle {
        let text = default_text
            .clone()
            .ok_or_else(|| syn::Error::new_spanned(attr, "toggle default missing"))?;
        default_bool = match text.to_ascii_lowercase().as_str() {
            "true" | "on" | "1" => true,
            "false" | "off" | "0" => false,
            _ => {
                return Err(syn::Error::new_spanned(
                    attr,
                    "toggle default must be true or false",
                ))
            }
        };
        default_text = Some(if default_bool { "ON" } else { "OFF" }.to_string());
    } else if kind == Kind::Enum {
        if choices.is_empty() {
            return Err(syn::Error::new_spanned(attr, "enum choices missing"));
        }
        let default = default_text
            .clone()
            .ok_or_else(|| syn::Error::new_spanned(attr, "enum default missing"))?;
        if !choices.iter().any(|choice| choice == &default) {
            return Err(syn::Error::new_spanned(
                attr,
                "enum default must be a choice",
            ));
        }
    } else if kind != Kind::Group && default_text.is_none() {
        return Err(syn::Error::new_spanned(attr, "setting default missing"));
    }
    if kind != Kind::Group && probe.is_none() {
        return Err(syn::Error::new_spanned(attr, "setting probe missing"));
    }
    if kind == Kind::Group && table.is_none() {
        return Err(syn::Error::new_spanned(attr, "group table missing"));
    }
    if kind != Kind::Group && max_len == 0 && (kind == Kind::Number || kind == Kind::NumberList) {
        return Err(syn::Error::new_spanned(
            attr,
            "text setting max_len missing",
        ));
    }
    if kind == Kind::NumberList && max_items == 0 {
        return Err(syn::Error::new_spanned(
            attr,
            "number_list max_items missing",
        ));
    }
    if !restart && kind != Kind::Group && apply.is_none() {
        return Err(syn::Error::new_spanned(
            attr,
            "non-restart setting needs apply = handler",
        ));
    }
    if restart && apply.is_some() {
        return Err(syn::Error::new_spanned(
            attr,
            "restart and apply are mutually exclusive",
        ));
    }
    if matches!(kind, Kind::Number | Kind::NumberList) {
        if min.is_none() || max.is_none() {
            return Err(syn::Error::new_spanned(
                attr,
                "number settings require min and max",
            ));
        }
        if allowed == 0 {
            return Err(syn::Error::new_spanned(
                attr,
                "text settings need at least one of digits/dot/comma/minus",
            ));
        }
    }
    if kind == Kind::Enum && choices.is_empty() {
        return Err(syn::Error::new_spanned(
            attr,
            "choice settings need choices",
        ));
    }
    for (name, value) in [
        ("label", Some(label.as_str())),
        ("key", Some(key.as_str())),
        ("default", default_text.as_deref()),
        ("legacy", legacy.as_deref()),
    ] {
        if let Some(value) = value {
            ensure_no_nul(value, name, attr)?;
        }
    }
    for choice in &choices {
        ensure_no_nul(choice, "choice", attr)?;
    }
    Ok(Some(FieldSpec {
        ident,
        ty: field.ty.clone(),
        kind,
        key,
        label,
        default_text: default_text.unwrap_or_default(),
        default_bool,
        restart,
        apply,
        legacy,
        choices,
        max_len,
        max_items,
        allowed,
        min: min.unwrap_or_else(|| syn::parse_quote!(0.0)),
        max: max.unwrap_or_else(|| syn::parse_quote!(0.0)),
        probe,
        table,
    }))
}

fn set_kind(
    current: &mut Option<Kind>,
    next: Kind,
    span: &impl quote::ToTokens,
) -> syn::Result<()> {
    if current.is_some() {
        return Err(syn::Error::new_spanned(span, "multiple setting kinds"));
    }
    *current = Some(next);
    Ok(())
}

fn expr_ident(expr: &Expr) -> syn::Result<Ident> {
    let Expr::Path(path) = expr else {
        return Err(syn::Error::new_spanned(expr, "expected identifier"));
    };
    path.path
        .get_ident()
        .cloned()
        .ok_or_else(|| syn::Error::new_spanned(path, "expected identifier"))
}

fn expr_string(expr: &Expr) -> syn::Result<String> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(value) => Ok(value.value()),
            Lit::Int(value) => Ok(value.base10_digits().to_string()),
            Lit::Float(value) => Ok(value.base10_digits().to_string()),
            so => Err(syn::Error::new_spanned(so, "expected string or number")),
        },
        other => Err(syn::Error::new_spanned(other, "expected literal")),
    }
}

fn expr_default(expr: &Expr) -> syn::Result<String> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(value) => Ok(value.value()),
            Lit::Int(value) => Ok(value.base10_digits().to_string()),
            Lit::Float(value) => Ok(value.base10_digits().to_string()),
            Lit::Bool(value) => Ok(value.value.to_string()),
            so => Err(syn::Error::new_spanned(so, "expected literal default")),
        },
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => {
            let inner = expr_default(&unary.expr)?;
            if inner.starts_with('-') {
                Err(syn::Error::new_spanned(unary, "invalid negative default"))
            } else {
                Ok(format!("-{inner}"))
            }
        }
        other => Err(syn::Error::new_spanned(other, "expected literal default")),
    }
}

fn ensure_no_nul(value: &str, what: &str, span: &impl quote::ToTokens) -> syn::Result<()> {
    if value.contains('\0') {
        return Err(syn::Error::new_spanned(
            span,
            format!("{what} must not contain an interior NUL"),
        ));
    }
    Ok(())
}

fn expr_u32(expr: &Expr) -> syn::Result<u32> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Int(value) => value.base10_parse(),
            Lit::Str(value) => value
                .value()
                .parse()
                .map_err(|_| syn::Error::new_spanned(value, "expected non-negative integer")),
            so => Err(syn::Error::new_spanned(so, "expected integer")),
        },
        other => Err(syn::Error::new_spanned(other, "expected integer")),
    }
}

fn cstr_const(ident: &Ident, value: &str) -> TokenStream2 {
    let bytes = Literal::byte_string(format!("{value}\0").as_bytes());
    quote! {
        const #ident: &'static ::std::ffi::CStr = unsafe {
            ::std::ffi::CStr::from_bytes_with_nul_unchecked(#bytes)
        };
    }
}

fn emit_declarations(struct_ident: &Ident, specs: &[FieldSpec]) -> TokenStream2 {
    let mut tokens = TokenStream2::new();
    for spec in specs {
        let (label_name, key_name, default_name, choices_name, legacy_name) =
            field_const_names(struct_ident, &spec.ident);
        let label = format_ident!("{}", label_name);
        tokens.extend(cstr_const(&label, &spec.label));
        if spec.kind != Kind::Group {
            let key = format_ident!("{}", key_name);
            tokens.extend(cstr_const(&key, &spec.key));
            if spec.kind != Kind::Toggle {
                let default = format_ident!("{}", default_name);
                tokens.extend(cstr_const(&default, &spec.default_text));
            }
            if spec.kind == Kind::Enum {
                let choices = format_ident!("{}", choices_name);
                tokens.extend(cstr_const(&choices, &spec.choices.join(";")));
            }
        }
        if let Some(legacy) = &spec.legacy {
            let legacy_ident = format_ident!("{}", legacy_name);
            tokens.extend(cstr_const(&legacy_ident, legacy));
        }
    }
    tokens
}

fn emit_entries(struct_ident: &Ident, specs: &[FieldSpec]) -> (Vec<TokenStream2>, usize) {
    let mut entries = Vec::new();
    for spec in specs {
        let (label_name, key_name, default_name, choices_name, legacy_name) =
            field_const_names(struct_ident, &spec.ident);
        let label = format_ident!("{}", label_name);
        let key = format_ident!("{}", key_name);
        let default = format_ident!("{}", default_name);
        let choices = format_ident!("{}", choices_name);
        let legacy = format_ident!("{}", legacy_name);
        let restart = spec.restart;
        let entry = match spec.kind {
            Kind::Group => {
                let table = spec
                    .table
                    .as_ref()
                    .expect("group table validated during parsing");
                quote! {
                    ::hf_mod_support::settings::EntryV4::group(
                        #label.as_ptr(),
                        #table.0.as_ptr(),
                        #table.0.len(),
                    )
                }
            }
            Kind::Toggle => {
                let default_bool = spec.default_bool;
                quote! {
                    ::hf_mod_support::settings::EntryV4::toggle(
                        #key.as_ptr(),
                        #label.as_ptr(),
                        #default_bool,
                        #restart,
                    )
                }
            }
            Kind::Keybind => quote! {
                ::hf_mod_support::settings::EntryV4::keybind(
                    #key.as_ptr(),
                    #label.as_ptr(),
                    #default.as_ptr(),
                    #restart,
                )
            },
            Kind::Number => {
                let max_len = spec.max_len;
                let allowed = spec.allowed;
                let min = &spec.min;
                let max = &spec.max;
                quote! {
                    ::hf_mod_support::settings::EntryV4::text_number(
                        #key.as_ptr(),
                        #label.as_ptr(),
                        #default.as_ptr(),
                        #max_len,
                        #allowed,
                        (#min) as f32,
                        (#max) as f32,
                        #restart,
                    )
                }
            }
            Kind::NumberList => {
                let max_len = spec.max_len;
                let max_items = spec.max_items;
                let allowed = spec.allowed;
                let min = &spec.min;
                let max = &spec.max;
                quote! {
                    ::hf_mod_support::settings::EntryV4::text_number_list(
                        #key.as_ptr(),
                        #label.as_ptr(),
                        #default.as_ptr(),
                        #max_len,
                        #max_items,
                        #allowed,
                        (#min) as f32,
                        (#max) as f32,
                        #restart,
                    )
                }
            }
            Kind::Enum => quote! {
                ::hf_mod_support::settings::EntryV4::enum_choice(
                    #key.as_ptr(),
                    #label.as_ptr(),
                    #default.as_ptr(),
                    #choices.as_ptr(),
                    #restart,
                )
            },
        };
        let entry = if spec.legacy.is_some() {
            quote! { #entry.legacy(#legacy.as_ptr()) }
        } else {
            entry
        };
        entries.push(entry);
    }
    let count = entries.len();
    (entries, count)
}

fn type_ident(ty: &syn::Type) -> syn::Result<Ident> {
    let syn::Type::Path(path) = ty else {
        return Err(syn::Error::new_spanned(
            ty,
            "group field must be a path type",
        ));
    };
    path.path
        .segments
        .last()
        .map(|segment| segment.ident.clone())
        .ok_or_else(|| syn::Error::new_spanned(ty, "group field type is empty"))
}

fn emit_apply_helper(
    struct_ident: &Ident,
    specs: &[FieldSpec],
    provider: bool,
) -> syn::Result<TokenStream2> {
    let mut arms = Vec::new();
    for spec in specs {
        if spec.kind == Kind::Group {
            continue;
        }
        let Some(handler) = &spec.apply else {
            continue;
        };
        let key = LitStr::new(&spec.key, Span::call_site());
        let call = handler_call(spec, handler);
        if provider {
            arms.push(quote! { #key => { #call } });
        } else {
            arms.push(quote! { #key => Some(#call) });
        }
    }
    let mut group_calls = Vec::new();
    for spec in specs.iter().filter(|spec| spec.kind == Kind::Group) {
        let ty = &spec.ty;
        let ty_ident = type_ident(ty)?;
        let helper = format_ident!("__hf_apply_{}", lower_name(&ty_ident));
        group_calls.push(quote! {
            if let Some(result) = <#ty>::#helper(key, value) {
                return result;
            }
        });
    }
    if provider {
        let fn_name = format_ident!("__hf_settings_apply_{}", lower_name(struct_ident));
        Ok(quote! {
            unsafe extern "C-unwind" fn #fn_name(
                key: *const ::std::ffi::c_char,
                value: *const ::std::ffi::c_char,
            ) -> i32 {
                if key.is_null() || value.is_null() {
                    return 0;
                }
                let Ok(key) = ::std::ffi::CStr::from_ptr(key).to_str() else {
                    return 0;
                };
                let Ok(value) = ::std::ffi::CStr::from_ptr(value).to_str() else {
                    return 0;
                };
                let accepted = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {
                    match key {
                        #(#arms,)*
                        _ => {
                            #(#group_calls)*
                            false
                        }
                    }
                }));
                if matches!(accepted, Ok(true)) { 1 } else { 0 }
            }
        })
    } else {
        let fn_name = format_ident!("__hf_apply_{}", lower_name(struct_ident));
        Ok(quote! {
            impl #struct_ident {
                pub(crate) fn #fn_name(key: &str, value: &str) -> Option<bool> {
                    match key {
                        #(#arms,)*
                        _ => {
                            #(#group_calls)*
                            None
                        }
                    }
                }
            }
        })
    }
}

fn handler_call(spec: &FieldSpec, handler: &Expr) -> TokenStream2 {
    let min = &spec.min;
    let max = &spec.max;
    match spec.kind {
        Kind::Toggle => {
            quote! {
                ::hf_mod_support::settings::parse_toggle(value)
                    .is_some_and(|parsed| (#handler)(parsed))
            }
        }
        Kind::Keybind => {
            quote! {
                ::hf_mod_support::settings::parse_key_code(value)
                    .is_some_and(|parsed| (#handler)(parsed))
            }
        }
        Kind::Number => {
            quote! {
                ::hf_mod_support::settings::parse_number_in_range(value, (#min) as f32, (#max) as f32)
                    .is_some_and(|parsed| (#handler)(parsed))
            }
        }
        Kind::NumberList => {
            let max_items = spec.max_items;
            quote! {
                ::hf_mod_support::settings::parse_number_list(
                    value,
                    #max_items as usize,
                    (#min) as f32,
                    (#max) as f32,
                )
                .is_some_and(|parsed| (#handler)(&parsed))
            }
        }
        Kind::Enum => {
            let choices = &spec.choices;
            quote! {
                {
                    const CHOICES: &[&str] = &[#(#choices),*];
                    CHOICES.contains(&value) && (#handler)(value)
                }
            }
        }
        Kind::Group => quote! { false },
    }
}

fn emit_verify(
    struct_ident: &Ident,
    specs: &[FieldSpec],
    root: &Option<Expr>,
    input: &DeriveInput,
    provider: bool,
) -> syn::Result<TokenStream2> {
    let root = root.as_ref().ok_or_else(|| {
        syn::Error::new_spanned(&input.ident, "missing #[settings(root = Config)]")
    })?;
    let mut checks = Vec::new();
    for spec in specs {
        let label = LitStr::new(&spec.label, Span::call_site());
        let default = LitStr::new(&spec.default_text, Span::call_site());
        if spec.kind == Kind::Group {
            let ty = &spec.ty;
            let ty_ident = type_ident(ty)?;
            let helper = format_ident!("verify_settings_defaults_{}", lower_name(&ty_ident));
            checks.push(quote! {
                <#ty>::#helper()?;
            });
            continue;
        }
        let probe = spec
            .probe
            .as_ref()
            .ok_or_else(|| syn::Error::new_spanned(&input.ident, "control missing probe"))?;
        match spec.kind {
            Kind::Toggle => {
                let default_bool = spec.default_bool;
                checks.push(quote! {
                    if (config.#probe) != #default_bool {
                        return Err(format!(
                            "{} default mismatch: manifest {} != config {:?}",
                            #label,
                            #default,
                            config.#probe
                        ));
                    }
                });
            }
            Kind::Keybind => {
                checks.push(quote! {
                    if ::hf_mod_support::settings::parse_key_code(#default)
                        != Some((config.#probe) as u32)
                    {
                        return Err(format!(
                            "{} default mismatch: manifest {} != config {:?}",
                            #label,
                            #default,
                            config.#probe
                        ));
                    }
                });
            }
            Kind::Number => {
                let min = &spec.min;
                let max = &spec.max;
                checks.push(quote! {
                    if ::hf_mod_support::settings::parse_number_in_range(
                        #default,
                        (#min) as f32,
                        (#max) as f32,
                    ) != Some((config.#probe) as f32)
                    {
                        return Err(format!(
                            "{} default mismatch: manifest {} != config {:?}",
                            #label,
                            #default,
                            config.#probe
                        ));
                    }
                });
            }
            Kind::NumberList => {
                checks.push(quote! {
                    if ::hf_mod_support::settings::format_number_list(&(config.#probe)) != #default {
                        return Err(format!(
                            "{} default mismatch: manifest {} != config {:?}",
                            #label,
                            #default,
                            config.#probe
                        ));
                    }
                });
            }
            Kind::Enum => {
                checks.push(quote! {
                    if config.#probe != #default {
                        return Err(format!(
                            "{} default mismatch: manifest {} != config {:?}",
                            #label,
                            #default,
                            config.#probe
                        ));
                    }
                });
            }
            Kind::Group => {}
        }
    }
    let verify_name = if provider {
        format_ident!("verify_settings_defaults")
    } else {
        format_ident!("verify_settings_defaults_{}", lower_name(struct_ident))
    };
    if provider {
        Ok(quote! {
            pub(crate) fn #verify_name() -> Result<(), String> {
                let config = <#root as ::core::default::Default>::default();
                #(#checks)*
                Ok(())
            }
        })
    } else {
        Ok(quote! {
            impl #struct_ident {
                pub(crate) fn #verify_name() -> Result<(), String> {
                    let config = <#root as ::core::default::Default>::default();
                    #(#checks)*
                    Ok(())
                }
            }
        })
    }
}
