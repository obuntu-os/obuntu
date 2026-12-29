//! `UTType` and `UTTagClass` of UniformTypeIdentifiers, and what they add to `URL`.
//!
//! A `UTType` is a reference to the `UTType` object of Objective-C; a tag class is its name.
//!
//! Not provided: `Codable`, and what the framework adds to `URLResourceValues` and
//! `NSItemProvider`.

use crate::calendar_overlay::{class, give, give_string, ns, send, string, text_of};
use crate::metadata::{self, MetadataResponse, KIND_STRUCT};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::uttypes;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

pub(crate) const TYPE: &str = "22UniformTypeIdentifiers6UTTypeV";
pub(crate) const TAG_CLASS: &str = "22UniformTypeIdentifiers10UTTagClassV";

/// `UTType` and `UTTagClass`.
fn types() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let module = crate::gtype::module_descriptor("UniformTypeIdentifiers");
        let define = |name: &str, key: &str, witnesses| {
            let d = crate::gtype::plain_descriptor(module, name, false);
            let md = metadata::alloc_type_metadata_with_vwt_args(witnesses, KIND_STRUCT, d as *const c_void, [0; 4]);
            metadata::register_mangled_type(key, md);
            md as u64
        };
        (define("UTType", TYPE, metadata::make_class_existential_vwt(8)), define("UTTagClass", TAG_CLASS, crate::value_witness::string_vwt()))
    })
}
extern "C" fn m_type(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().0 as *const c_void, state: 0 }
}
extern "C" fn m_tag_class(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().1 as *const c_void, state: 0 }
}

/// The object of the type at `p`, nil for none.
fn at(p: u64) -> u64 {
    if is_nil(types().0, p) { 0 } else { rd64(p) }
}
/// The text of the tag class at `p`, for Objective-C.
fn tag_class(p: u64) -> u64 {
    ns(&crate::stdlib::SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string())
}
/// Lets go of the text an initialiser was given.
fn drop_text(f: &SwiftFrame) {
    crate::heap::swift_bridgeObjectRelease(f.arg(1) as *mut _);
}
/// Makes a type of a text and maybe the one it is a kind of, both given for good.
fn made(f: &mut SwiftFrame, message: &str, optional: bool) {
    let r = send(class(c"UTType"), message, &[ns(&string(f, 0)), at(f.arg(2))]);
    give(f, r);
    drop_text(f);
    destroy(if optional { optional_of(types().0) } else { types().0 }, f.arg(2));
}
fn says(f: &mut SwiftFrame, message: &str) {
    let t = text_of(send(rd64(f.self_), message, &[]));
    give_string(f, t);
}
fn asks(f: &mut SwiftFrame, message: &str) {
    let other = if f.arg(0) != 0 && message.ends_with(':') { rd64(f.arg(0)) } else { 0 };
    f.ret1(send(rd64(f.self_), message, &[other]) & 1);
}
/// Collections, from Objective-C's.
fn native(result: Result<u64, (u64, u64)>) -> u64 {
    result.unwrap_or_else(|_| fatal("a uniform type's description is not what it should be"))
}
/// Gives back the URL at self, changed; `f.indirect` is where it goes.
fn new_url(f: &SwiftFrame, out: u64, message: &str, arguments: &[u64]) {
    wr64(out, retain(send(rd64(f.self_), message, arguments)));
}
fn change_url(f: &SwiftFrame, message: &str, arguments: &[u64]) {
    let old = rd64(f.self_);
    new_url(f, f.self_, message, arguments);
    release(old);
}
const ADD_NAME: &str = "URLByAppendingPathComponent:conformingToType:";
const ADD_ENDING: &str = "URLByAppendingPathExtensionForType:";

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert(concat!("_$s", $symbol), crate::swift_entry_addr!($entry));)*)*
        }
    };
}
// self = &type
functions! {
    obuntu_aot_uttype_init, t_init, ["22UniformTypeIdentifiers6UTTypeVyACSgSScfC"], |f| {
        give(f, send(class(c"UTType"), "typeWithIdentifier:", &[ns(&string(f, 0))]));
        drop_text(f);
    };
    obuntu_aot_uttype_init_ending, t_init_ending, ["22UniformTypeIdentifiers6UTTypeV17filenameExtension12conformingToACSgSS_ACtcfC"], |f|
        made(f, "typeWithFilenameExtension:conformingToType:", false);
    obuntu_aot_uttype_init_mime, t_init_mime, ["22UniformTypeIdentifiers6UTTypeV04mimeB012conformingToACSgSS_ACtcfC"], |f| made(f, "typeWithMIMEType:conformingToType:", false);
    obuntu_aot_uttype_init_exported, t_init_exported, ["22UniformTypeIdentifiers6UTTypeV10exportedAs12conformingToACSS_ACSgtcfC"], |f|
        made(f, "exportedTypeWithIdentifier:conformingToType:", true);
    obuntu_aot_uttype_init_imported, t_init_imported, ["22UniformTypeIdentifiers6UTTypeV10importedAs12conformingToACSS_ACSgtcfC"], |f|
        made(f, "importedTypeWithIdentifier:conformingToType:", true);
    // init?(tag:tagClass:conformingTo:): arg0-1 = the tag, arg2 = &class, arg3 = &type?
    obuntu_aot_uttype_init_tag, t_init_tag, ["22UniformTypeIdentifiers6UTTypeV3tag0E5Class12conformingToACSgSS_AA05UTTagF0VAGtcfC"], |f| {
        give(f, send(class(c"UTType"), "typeWithTag:tagClass:conformingToType:", &[ns(&string(f, 0)), tag_class(f.arg(2)), at(f.arg(3))]));
        drop_text(f);
        destroy(types().1, f.arg(2));
        destroy(optional_of(types().0), f.arg(3));
    };
    // types(tag:tagClass:conformingTo:), the same but only lent
    obuntu_aot_uttype_all, t_all, ["22UniformTypeIdentifiers6UTTypeV5types3tag0F5Class12conformingToSayACGSS_AA05UTTagG0VACSgtFZ"], |f| {
        let all = send(class(c"UTType"), "typesWithTag:tagClass:conformingToType:", &[ns(&string(f, 0)), tag_class(f.arg(2)), at(f.arg(3))]);
        f.ret1(native(crate::from_objc::array(&crate::from_objc::array_items(all), types().0)));
    };
    obuntu_aot_uttype_id, t_id, ["22UniformTypeIdentifiers6UTTypeV10identifierSSvg", "22UniformTypeIdentifiers6UTTypeV11descriptionSSvg", "22UniformTypeIdentifiers6UTTypeV16debugDescriptionSSvg"], |f| says(f, "identifier");
    obuntu_aot_uttype_ending, t_ending, ["22UniformTypeIdentifiers6UTTypeV26preferredFilenameExtensionSSSgvg"], |f| says(f, "preferredFilenameExtension");
    obuntu_aot_uttype_mime, t_mime, ["22UniformTypeIdentifiers6UTTypeV17preferredMIMETypeSSSgvg"], |f| says(f, "preferredMIMEType");
    obuntu_aot_uttype_localized, t_localized, ["22UniformTypeIdentifiers6UTTypeV20localizedDescriptionSSSgvg"], |f| says(f, "localizedDescription");
    obuntu_aot_uttype_version, t_version, ["22UniformTypeIdentifiers6UTTypeV7versionSiSgvg"], |f| {
        let v = send(rd64(f.self_), "version", &[]);
        if v == 0 { f.ret2(0, 1) } else { f.ret2(send(v, "integerValue", &[]), 0) }
    };
    obuntu_aot_uttype_reference, t_reference, ["22UniformTypeIdentifiers6UTTypeV12referenceURL10Foundation0F0VSgvg"], |f| give(f, send(rd64(f.self_), "referenceURL", &[]));
    obuntu_aot_uttype_is_dynamic, t_is_dynamic, ["22UniformTypeIdentifiers6UTTypeV9isDynamicSbvg"], |f| asks(f, "isDynamic");
    obuntu_aot_uttype_is_declared, t_is_declared, ["22UniformTypeIdentifiers6UTTypeV10isDeclaredSbvg"], |f| asks(f, "isDeclared");
    obuntu_aot_uttype_is_public, t_is_public, ["22UniformTypeIdentifiers6UTTypeV8isPublicSbvg"], |f| asks(f, "isPublicType");
    obuntu_aot_uttype_conforms, t_conforms, ["22UniformTypeIdentifiers6UTTypeV8conforms2toSbAC_tF"], |f| asks(f, "conformsToType:");
    obuntu_aot_uttype_above, t_above, ["22UniformTypeIdentifiers6UTTypeV11isSupertype2ofSbAC_tF"], |f| asks(f, "isSupertypeOfType:");
    obuntu_aot_uttype_below, t_below, ["22UniformTypeIdentifiers6UTTypeV9isSubtype2ofSbAC_tF"], |f| asks(f, "isSubtypeOfType:");
    obuntu_aot_uttype_tags, t_tags, ["22UniformTypeIdentifiers6UTTypeV4tagsSDyAA10UTTagClassVSaySSGGvg"], |f| {
        let (key, all) = (types().1, crate::from_objc::dictionary_items(send(rd64(f.self_), "tags", &[])));
        f.ret1(native(crate::from_objc::table(&all, key, array_of(known_type("SS")), conforms(key, known_protocol("SH")))));
    };
    obuntu_aot_uttype_supertypes, t_supertypes, ["22UniformTypeIdentifiers6UTTypeV10supertypesShyACGvg"], |f| {
        let (key, all) = (types().0, crate::from_objc::set_items(send(rd64(f.self_), "supertypes", &[])));
        f.ret1(native(crate::from_objc::table(&all, key, 0, conforms(key, known_protocol("SH")))));
    };
    obuntu_aot_uttype_to_object, t_to_object, ["22UniformTypeIdentifiers6UTTypeV19_bridgeToObjectiveCSoABCyF"], |f| f.ret1(retain(rd64(f.self_)));
    obuntu_aot_uttype_from_object, t_from_object, ["22UniformTypeIdentifiers6UTTypeV36_unconditionallyBridgeFromObjectiveCyACSoABCSgFZ"], |f| {
        if f.arg(0) == 0 {
            fatal("Unexpectedly found nil while unwrapping an Optional value");
        }
        give(f, f.arg(0));
    };
    // ==: arg0/1 = &lhs, &rhs
    obuntu_aot_uttype_eq, t_eq, ["22UniformTypeIdentifiers6UTTypeV2eeoiySbAC_ACtFZ"], |f| f.ret1(send(rd64(f.arg(0)), "isEqual:", &[rd64(f.arg(1))]) & 1);

    obuntu_aot_uttag_init, g_init, ["22UniformTypeIdentifiers10UTTagClassV8rawValueACSS_tcfC"], |f| {
        wr64(f.indirect, f.arg(0));
        wr64(f.indirect + 8, f.arg(1));
    };
    obuntu_aot_uttag_raw, g_raw, ["22UniformTypeIdentifiers10UTTagClassV8rawValueSSvg"], |f| {
        crate::heap::swift_bridgeObjectRetain(rd64(f.self_ + 8) as *mut c_void);
        f.ret2(rd64(f.self_), rd64(f.self_ + 8));
    };
    obuntu_aot_uttag_ending, g_ending, ["22UniformTypeIdentifiers10UTTagClassV17filenameExtensionACvgZ"], |f| give_class(f, uttypes::EXTENSION);
    obuntu_aot_uttag_mime, g_mime, ["22UniformTypeIdentifiers10UTTagClassV04mimeB0ACvgZ"], |f| give_class(f, uttypes::MIME);

    // self = &url; arg0-1 = the name, arg2 = &type
    obuntu_aot_url_append_typed, u_append_typed, ["10Foundation3URLV22UniformTypeIdentifiersE22appendingPathComponent_12conformingToACSS_AD6UTTypeVtF"], |f|
        new_url(f, f.indirect, ADD_NAME, &[ns(&string(f, 0)), rd64(f.arg(2))]);
    obuntu_aot_url_append_typed_mut, u_append_typed_mut, ["10Foundation3URLV22UniformTypeIdentifiersE19appendPathComponent_12conformingToySS_AD6UTTypeVtF"], |f|
        change_url(f, ADD_NAME, &[ns(&string(f, 0)), rd64(f.arg(2))]);
    obuntu_aot_url_append_type, u_append_type, ["10Foundation3URLV22UniformTypeIdentifiersE22appendingPathExtension3forAcD6UTTypeV_tF"], |f| new_url(f, f.indirect, ADD_ENDING, &[rd64(f.arg(0))]);
    obuntu_aot_url_append_type_mut, u_append_type_mut, ["10Foundation3URLV22UniformTypeIdentifiersE19appendPathExtension3foryAD6UTTypeV_tF"], |f| change_url(f, ADD_ENDING, &[rd64(f.arg(0))]);
}
fn give_class(f: &SwiftFrame, name: &str) {
    let s = crate::stdlib::SwiftString::from_bytes(name.as_bytes());
    wr64(f.indirect, s.count_and_flags);
    wr64(f.indirect + 8, s.object);
}

macro_rules! constants {
    ($($entry:ident, $symbol:literal, $id:literal;)*) => {
        $(mod $entry {
            extern "C" fn body(f: &mut crate::swiftcc::SwiftFrame) {
                crate::calendar_overlay::give(f, obuntu_abi_foundation::uttypes::uttype($id) as u64);
            }
            crate::swift_entry!($entry, body);
        })*
        fn register_constants(syms: &mut HashMap<&'static str, usize>) {
            $(syms.insert(concat!("_$s22UniformTypeIdentifiers6UTTypeV", $symbol), crate::swift_entry_addr!($entry));)*
        }
    };
}
// Their names as Swift 6 writes them.
constants! {
    obuntu_aot_uttype_item, "4itemACvgZ", "public.item";
    obuntu_aot_uttype_content, "7contentACvgZ", "public.content";
    obuntu_aot_uttype_composite_content, "16compositeContentACvgZ", "public.composite-content";
    obuntu_aot_uttype_disk_image, "9diskImageACvgZ", "public.disk-image";
    obuntu_aot_uttype_data, "4dataACvgZ", "public.data";
    obuntu_aot_uttype_directory, "9directoryACvgZ", "public.directory";
    obuntu_aot_uttype_resolvable, "10resolvableACvgZ", "com.apple.resolvable";
    obuntu_aot_uttype_symbolic_link, "12symbolicLinkACvgZ", "public.symlink";
    obuntu_aot_uttype_executable, "10executableACvgZ", "public.executable";
    obuntu_aot_uttype_mount_point, "10mountPointACvgZ", "com.apple.mount-point";
    obuntu_aot_uttype_alias_file, "9aliasFileACvgZ", "com.apple.alias-file";
    obuntu_aot_uttype_url_bookmark_data, "15urlBookmarkDataACvgZ", "com.apple.bookmark";
    obuntu_aot_uttype_url, "3urlACvgZ", "public.url";
    obuntu_aot_uttype_file_url, "7fileURLACvgZ", "public.file-url";
    obuntu_aot_uttype_text, "4textACvgZ", "public.text";
    obuntu_aot_uttype_plain_text, "9plainTextACvgZ", "public.plain-text";
    obuntu_aot_uttype_utf8_plain_text, "13utf8PlainTextACvgZ", "public.utf8-plain-text";
    obuntu_aot_uttype_utf16_external_plain_text, "22utf16ExternalPlainTextACvgZ", "public.utf16-external-plain-text";
    obuntu_aot_uttype_utf16_plain_text, "14utf16PlainTextACvgZ", "public.utf16-plain-text";
    obuntu_aot_uttype_delimited_text, "13delimitedTextACvgZ", "public.delimited-values-text";
    obuntu_aot_uttype_comma_separated_text, "18commaSeparatedTextACvgZ", "public.comma-separated-values-text";
    obuntu_aot_uttype_tab_separated_text, "16tabSeparatedTextACvgZ", "public.tab-separated-values-text";
    obuntu_aot_uttype_utf8_tab_separated_text, "20utf8TabSeparatedTextACvgZ", "public.utf8-tab-separated-values-text";
    obuntu_aot_uttype_rtf, "3rtfACvgZ", "public.rtf";
    obuntu_aot_uttype_html, "4htmlACvgZ", "public.html";
    obuntu_aot_uttype_xml, "3xmlACvgZ", "public.xml";
    obuntu_aot_uttype_yaml, "4yamlACvgZ", "public.yaml";
    obuntu_aot_uttype_css, "3cssACvgZ", "public.css";
    obuntu_aot_uttype_source_code, "10sourceCodeACvgZ", "public.source-code";
    obuntu_aot_uttype_assembly_language_source, "22assemblyLanguageSourceACvgZ", "public.assembly-source";
    obuntu_aot_uttype_c_source, "7cSourceACvgZ", "public.c-source";
    obuntu_aot_uttype_objective_csource, "16objectiveCSourceACvgZ", "public.objective-c-source";
    obuntu_aot_uttype_swift_source, "11swiftSourceACvgZ", "public.swift-source";
    obuntu_aot_uttype_c_plus_plus_source, "05cPlusE6SourceACvgZ", "public.c-plus-plus-source";
    obuntu_aot_uttype_objective_cplus_plus_source, "24objectiveCPlusPlusSourceACvgZ", "public.objective-c-plus-plus-source";
    obuntu_aot_uttype_c_header, "7cHeaderACvgZ", "public.c-header";
    obuntu_aot_uttype_c_plus_plus_header, "05cPlusE6HeaderACvgZ", "public.c-plus-plus-header";
    obuntu_aot_uttype_script, "6scriptACvgZ", "public.script";
    obuntu_aot_uttype_apple_script, "11appleScriptACvgZ", "com.apple.applescript.text";
    obuntu_aot_uttype_osa_script, "9osaScriptACvgZ", "com.apple.applescript.script";
    obuntu_aot_uttype_osa_script_bundle, "15osaScriptBundleACvgZ", "com.apple.applescript.script-bundle";
    obuntu_aot_uttype_java_script, "10javaScriptACvgZ", "com.netscape.javascript-source";
    obuntu_aot_uttype_shell_script, "11shellScriptACvgZ", "public.shell-script";
    obuntu_aot_uttype_perl_script, "10perlScriptACvgZ", "public.perl-script";
    obuntu_aot_uttype_python_script, "12pythonScriptACvgZ", "public.python-script";
    obuntu_aot_uttype_ruby_script, "10rubyScriptACvgZ", "public.ruby-script";
    obuntu_aot_uttype_php_script, "9phpScriptACvgZ", "public.php-script";
    obuntu_aot_uttype_makefile, "8makefileACvgZ", "public.make-source";
    obuntu_aot_uttype_json, "4jsonACvgZ", "public.json";
    obuntu_aot_uttype_geo_json, "7geoJSONACvgZ", "public.geojson";
    obuntu_aot_uttype_property_list, "12propertyListACvgZ", "com.apple.property-list";
    obuntu_aot_uttype_xml_property_list, "15xmlPropertyListACvgZ", "com.apple.xml-property-list";
    obuntu_aot_uttype_binary_property_list, "18binaryPropertyListACvgZ", "com.apple.binary-property-list";
    obuntu_aot_uttype_pdf, "3pdfACvgZ", "com.adobe.pdf";
    obuntu_aot_uttype_rtfd, "4rtfdACvgZ", "com.apple.rtfd";
    obuntu_aot_uttype_flat_rtfd, "8flatRTFDACvgZ", "com.apple.flat-rtfd";
    obuntu_aot_uttype_web_archive, "10webArchiveACvgZ", "com.apple.webarchive";
    obuntu_aot_uttype_image, "5imageACvgZ", "public.image";
    obuntu_aot_uttype_jpeg, "4jpegACvgZ", "public.jpeg";
    obuntu_aot_uttype_tiff, "4tiffACvgZ", "public.tiff";
    obuntu_aot_uttype_gif, "3gifACvgZ", "com.compuserve.gif";
    obuntu_aot_uttype_png, "3pngACvgZ", "public.png";
    obuntu_aot_uttype_icns, "4icnsACvgZ", "com.apple.icns";
    obuntu_aot_uttype_bmp, "3bmpACvgZ", "com.microsoft.bmp";
    obuntu_aot_uttype_ico, "3icoACvgZ", "com.microsoft.ico";
    obuntu_aot_uttype_raw_image, "8rawImageACvgZ", "public.camera-raw-image";
    obuntu_aot_uttype_svg, "3svgACvgZ", "public.svg-image";
    obuntu_aot_uttype_live_photo, "9livePhotoACvgZ", "com.apple.live-photo";
    obuntu_aot_uttype_heif, "4heifACvgZ", "public.heif-standard";
    obuntu_aot_uttype_heic, "4heicACvgZ", "public.heic";
    obuntu_aot_uttype_heics, "5heicsACvgZ", "public.heics";
    obuntu_aot_uttype_web_p, "4webPACvgZ", "org.webmproject.webp";
    obuntu_aot_uttype_exr, "3exrACvgZ", "com.ilm.openexr-image";
    obuntu_aot_uttype_dng, "3dngACvgZ", "com.adobe.raw-image";
    obuntu_aot_uttype_jpegxl, "6jpegxlACvgZ", "public.jpeg-xl";
    obuntu_aot_uttype_three_dcontent, "13threeDContentACvgZ", "public.3d-content";
    obuntu_aot_uttype_usd, "3usdACvgZ", "com.pixar.universal-scene-description";
    obuntu_aot_uttype_usdz, "4usdzACvgZ", "com.pixar.universal-scene-description-mobile";
    obuntu_aot_uttype_reality_file, "11realityFileACvgZ", "com.apple.reality";
    obuntu_aot_uttype_scene_kit_scene, "13sceneKitSceneACvgZ", "com.apple.scenekit.scene";
    obuntu_aot_uttype_ar_reference_object, "17arReferenceObjectACvgZ", "com.apple.arobject";
    obuntu_aot_uttype_audiovisual_content, "18audiovisualContentACvgZ", "public.audiovisual-content";
    obuntu_aot_uttype_movie, "5movieACvgZ", "public.movie";
    obuntu_aot_uttype_video, "5videoACvgZ", "public.video";
    obuntu_aot_uttype_audio, "5audioACvgZ", "public.audio";
    obuntu_aot_uttype_quick_time_movie, "14quickTimeMovieACvgZ", "com.apple.quicktime-movie";
    obuntu_aot_uttype_mpeg, "4mpegACvgZ", "public.mpeg";
    obuntu_aot_uttype_mpeg2_video, "10mpeg2VideoACvgZ", "public.mpeg-2-video";
    obuntu_aot_uttype_mpeg2_transport_stream, "20mpeg2TransportStreamACvgZ", "public.mpeg-2-transport-stream";
    obuntu_aot_uttype_mp3, "3mp3ACvgZ", "public.mp3";
    obuntu_aot_uttype_mpeg4_movie, "10mpeg4MovieACvgZ", "public.mpeg-4";
    obuntu_aot_uttype_mpeg4_audio, "10mpeg4AudioACvgZ", "public.mpeg-4-audio";
    obuntu_aot_uttype_apple_protected_mpeg4_audio, "24appleProtectedMPEG4AudioACvgZ", "com.apple.protected-mpeg-4-audio";
    obuntu_aot_uttype_apple_protected_mpeg4_video, "24appleProtectedMPEG4VideoACvgZ", "com.apple.protected-mpeg-4-video";
    obuntu_aot_uttype_avi, "3aviACvgZ", "public.avi";
    obuntu_aot_uttype_aiff, "4aiffACvgZ", "public.aiff-audio";
    obuntu_aot_uttype_wav, "3wavACvgZ", "com.microsoft.waveform-audio";
    obuntu_aot_uttype_midi, "4midiACvgZ", "public.midi-audio";
    obuntu_aot_uttype_playlist, "8playlistACvgZ", "public.playlist";
    obuntu_aot_uttype_m3u_playlist, "11m3uPlaylistACvgZ", "public.m3u-playlist";
    obuntu_aot_uttype_folder, "6folderACvgZ", "public.folder";
    obuntu_aot_uttype_volume, "6volumeACvgZ", "public.volume";
    obuntu_aot_uttype_package, "7packageACvgZ", "com.apple.package";
    obuntu_aot_uttype_bundle, "6bundleACvgZ", "com.apple.bundle";
    obuntu_aot_uttype_plugin_bundle, "12pluginBundleACvgZ", "com.apple.plugin";
    obuntu_aot_uttype_spotlight_importer, "17spotlightImporterACvgZ", "com.apple.metadata-importer";
    obuntu_aot_uttype_quick_look_generator, "18quickLookGeneratorACvgZ", "com.apple.quicklook-generator";
    obuntu_aot_uttype_xpc_service, "10xpcServiceACvgZ", "com.apple.xpc-service";
    obuntu_aot_uttype_framework, "9frameworkACvgZ", "com.apple.framework";
    obuntu_aot_uttype_application, "11applicationACvgZ", "com.apple.application";
    obuntu_aot_uttype_application_bundle, "17applicationBundleACvgZ", "com.apple.application-bundle";
    obuntu_aot_uttype_application_extension, "20applicationExtensionACvgZ", "com.apple.application-and-system-extension";
    obuntu_aot_uttype_unix_executable, "14unixExecutableACvgZ", "public.unix-executable";
    obuntu_aot_uttype_exe, "3exeACvgZ", "com.microsoft.windows-executable";
    obuntu_aot_uttype_system_preferences_pane, "21systemPreferencesPaneACvgZ", "com.apple.systempreference.prefpane";
    obuntu_aot_uttype_archive, "7archiveACvgZ", "public.archive";
    obuntu_aot_uttype_gzip, "4gzipACvgZ", "org.gnu.gnu-zip-archive";
    obuntu_aot_uttype_bz2, "3bz2ACvgZ", "public.bzip2-archive";
    obuntu_aot_uttype_zip, "3zipACvgZ", "public.zip-archive";
    obuntu_aot_uttype_apple_archive, "12appleArchiveACvgZ", "com.apple.archive";
    obuntu_aot_uttype_tar_archive, "10tarArchiveACvgZ", "public.tar-archive";
    obuntu_aot_uttype_spreadsheet, "11spreadsheetACvgZ", "public.spreadsheet";
    obuntu_aot_uttype_presentation, "12presentationACvgZ", "public.presentation";
    obuntu_aot_uttype_database, "8databaseACvgZ", "public.database";
    obuntu_aot_uttype_message, "7messageACvgZ", "public.message";
    obuntu_aot_uttype_contact, "7contactACvgZ", "public.contact";
    obuntu_aot_uttype_v_card, "5vCardACvgZ", "public.vcard";
    obuntu_aot_uttype_to_do_item, "8toDoItemACvgZ", "public.to-do-item";
    obuntu_aot_uttype_calendar_event, "13calendarEventACvgZ", "public.calendar-event";
    obuntu_aot_uttype_email_message, "12emailMessageACvgZ", "public.email-message";
    obuntu_aot_uttype_internet_location, "16internetLocationACvgZ", "com.apple.internet-location";
    obuntu_aot_uttype_internet_shortcut, "16internetShortcutACvgZ", "com.microsoft.internet-shortcut";
    obuntu_aot_uttype_font, "4fontACvgZ", "public.font";
    obuntu_aot_uttype_bookmark, "8bookmarkACvgZ", "public.bookmark";
    obuntu_aot_uttype_pkcs12, "6pkcs12ACvgZ", "com.rsa.pkcs-12";
    obuntu_aot_uttype_x509_certificate, "15x509CertificateACvgZ", "public.x509-certificate";
    obuntu_aot_uttype_epub, "4epubACvgZ", "org.idpf.epub-container";
    obuntu_aot_uttype_log, "3logACvgZ", "public.log";
    obuntu_aot_uttype_ahap, "4ahapACvgZ", "com.apple.haptics.ahap";
    obuntu_aot_uttype_link_presentation_metadata, "24linkPresentationMetadataACvgZ", "com.apple.linkpresentation.metadata";
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    register_functions(syms);
    register_constants(syms);
    let (ty, tag) = types();
    for (name, t, accessor) in [(TYPE, ty, m_type as *const () as usize), (TAG_CLASS, tag, m_tag_class as *const () as usize)] {
        syms.insert(format!("_$s{name}Ma").leak(), accessor);
        syms.insert(format!("_$s{name}Mn").leak(), descriptor_of(t) as usize);
        syms.insert(format!("_$s{name}N").leak(), t as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdlib::SwiftString;

    #[test]
    fn swift_code_asks_about_types() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let f = |name: &str| syms[format!("_$s22UniformTypeIdentifiers{name}").as_str()] as u64;
        let value = || Box::leak(Box::new([0u64; 4])).as_mut_ptr() as u64;
        let text = |t: &str| {
            let s = SwiftString::from_bytes(t.as_bytes());
            [s.count_and_flags, s.object]
        };
        let said = |name: &str, p: u64| {
            let r = call(f(name), p, 0, &[0]);
            (r.ints[1] != 0).then(|| SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string())
        };
        let constant = |name: &str| {
            let v = value();
            call(f(name), 0, v, &[]);
            v
        };
        let (png, image) = (constant("6UTTypeV3pngACvgZ"), constant("6UTTypeV5imageACvgZ"));
        assert_eq!(said("6UTTypeV10identifierSSvg", png).as_deref(), Some("public.png"));
        assert_eq!(call(f("6UTTypeV8conforms2toSbAC_tF"), png, 0, &[image]).ints[0] & 1, 1);
        assert_eq!(call(f("6UTTypeV8conforms2toSbAC_tF"), image, 0, &[png]).ints[0] & 1, 0);

        let (made, kind, t) = (value(), constant("6UTTypeV4dataACvgZ"), text("jpg"));
        call(f("6UTTypeV17filenameExtension12conformingToACSgSS_ACtcfC"), 0, made, &[t[0], t[1], kind]);
        assert_eq!(said("6UTTypeV17preferredMIMETypeSSSgvg", made).as_deref(), Some("image/jpeg"));
        assert_eq!(call(f("6UTTypeV2eeoiySbAC_ACtFZ"), 0, 0, &[made, constant("6UTTypeV4jpegACvgZ")]).ints[0] & 1, 1);
        let t = text("org.example.nobody");
        call(f("6UTTypeVyACSgSScfC"), 0, made, &t);
        assert!(is_nil(types().0, made));

        // Collections, of values that can be looked up.
        let above = call(f("6UTTypeV10supertypesShyACGvg"), png, 0, &[]).ints[0];
        let ids: Vec<_> = crate::hash_table::set_elements(&above as *const u64 as u64, types().0).into_iter().filter_map(|p| said("6UTTypeV10identifierSSvg", p)).collect();
        assert!(ids.iter().any(|i| i == "public.image") && !ids.iter().any(|i| i == "public.png"));
        assert_eq!(rd64(call(f("6UTTypeV4tagsSDyAA10UTTagClassVSaySSGGvg"), png, 0, &[]).ints[0] + 16), 2);
        let (t, class) = (text("svg"), constant("10UTTagClassV17filenameExtensionACvgZ"));
        let all = call(f("6UTTypeV5types3tag0F5Class12conformingToSayACGSS_AA05UTTagG0VACSgtFZ"), 0, 0, &[t[0], t[1], class, image]).ints[0];
        assert_eq!((rd64(all + 16), said("6UTTypeV10identifierSSvg", all + 32).as_deref()), (1, Some("public.svg-image")));

        let (url, t) = (value(), text("/x"));
        call(syms["_$s10Foundation3URLV15fileURLWithPathACSSh_tcfC"] as u64, 0, url, &t);
        let t = text("a");
        call(syms["_$s10Foundation3URLV22UniformTypeIdentifiersE19appendPathComponent_12conformingToySS_AD6UTTypeVtF"] as u64, url, 0, &[t[0], t[1], png]);
        assert_eq!(text_of(send(rd64(url), "path", &[])).as_deref(), Some("/x/a.png"));
    }
}
