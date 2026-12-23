//! Generate one typed adapter next to each command. Only commands listed in
//! app/dispatch.rs can be reached through the private Electron pipe.
use heck::ToLowerCamelCase;
use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, FnArg, ItemFn, Pat, ReturnType, Type};

#[proc_macro_attribute]
pub fn command(_: TokenStream, input: TokenStream) -> TokenStream {
    let function = parse_macro_input!(input as ItemFn);
    let name = &function.sig.ident;
    let args = function.sig.inputs.iter().map(|arg| {
        let FnArg::Typed(arg) = arg else { panic!("expected a function") };
        let Pat::Ident(pat) = &*arg.pat else { panic!("expected a named parameter") };
        let Type::Path(ty) = &*arg.ty else { panic!("expected a path type") };
        let key = pat.ident.to_string().to_lower_camel_case();
        match ty.path.segments.last().unwrap().ident.to_string().as_str() {
            "AppHandle" | "WebviewWindow" => quote!(app.clone()),
            "State" => quote!(app.state()),
            _ => quote!(serde_json::from_value(args.get_mut(#key).map(serde_json::Value::take)
                .unwrap_or_default()).map_err(|e| format!("invalid {}: {e}", #key))?),
        }
    });
    let mut call = quote!(super::#name(#(#args),*));
    if function.sig.asyncness.is_some() {
        call = quote!(#call.await);
    }
    if let ReturnType::Type(_, ty) = &function.sig.output {
        if matches!(&**ty, Type::Path(p) if p.path.segments.last().unwrap().ident == "Result") {
            call = quote!(#call?);
        }
    }
    let body = quote!({ serde_json::to_value(#call).map_err(|e| e.to_string()) });
    let task = if function.sig.asyncness.is_some() {
        quote!(crate::ipc::async_runtime::spawn(async move #body))
    } else {
        quote!(crate::ipc::async_runtime::spawn_blocking(move || #body))
    };
    quote! {
        #function
        pub(crate) mod #name {
            #[allow(unused_variables, unused_mut)]
            pub(crate) fn invoke(app: crate::ipc::AppHandle, mut args: serde_json::Value) -> crate::ipc::Task {
                #task
            }
        }
    }.into()
}

#[proc_macro]
pub fn dispatch(input: TokenStream) -> TokenStream {
    use syn::{punctuated::Punctuated, Path, Token};
    let paths = parse_macro_input!(input with Punctuated::<Path, Token![,]>::parse_terminated);
    let arms = paths.iter().map(|path| {
        let name = path.segments.last().unwrap().ident.to_string();
        quote!(#name => #path::invoke,)
    });
    quote! {
        pub(crate) fn dispatch(
            app: crate::ipc::AppHandle,
            command: &str,
            args: serde_json::Value,
        ) -> Option<crate::ipc::Task> {
            let invoke: fn(_, _) -> _ = match command {
                #(#arms)*
                _ => return None,
            };
            Some(invoke(app, args))
        }
    }.into()
}
