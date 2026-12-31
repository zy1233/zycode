//! What only Android can do: keep a key that no file has (the Android Keystore), and ask who holds
//! the phone (the screen lock).

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use nsh::activity::{self, ActivityError, ActivityResult, RESULT_OK};
use nsh::jni::JNIEnv;
use nsh::jni::errors::Result as JniResult;
use nsh::jni::objects::{JByteArray, JObject, JString, JValue};
use zycode_client::phone::{Asking, NotConfirmed, Owner, Phone};
use zycode_client::{KeyVault, RemoteStore};

pub fn phone() -> Result<Phone, String> {
    let (home, model) = in_java("read the folder of the app", |env| {
        let folder = env.call_method(context(), "getFilesDir", "()Ljava/io/File;", &[])?;
        let folder = env.call_method(folder.l()?, "getPath", "()Ljava/lang/String;", &[])?;
        let model = env.get_static_field("android/os/Build", "MODEL", "Ljava/lang/String;")?;
        Ok((text(env, folder.l()?)?, text(env, model.l()?)?))
    })?;
    let home = PathBuf::from(home).join("zycode");
    let store = RemoteStore::sealed(&home, Arc::new(Keystore));
    Ok(Phone::new(store, Arc::new(ScreenLock), &model))
}

/// `what` is for the error text.
fn in_java<T>(what: &str, call: impl FnOnce(&mut JNIEnv<'_>) -> JniResult<T>) -> Result<T, String> {
    nsh::with_env(call).map_err(|error| format!("Android could not {what}: {error}"))
}

/// The `Context` of the application.
fn context() -> JObject<'static> {
    let context = ndk_context::android_context().context();
    // SAFETY: a global reference that NSH keeps for the life of the process. A `JObject` does not
    // delete what it refers to.
    unsafe { JObject::from_raw(context.cast()) }
}

fn text(env: &mut JNIEnv<'_>, text: JObject<'_>) -> JniResult<String> {
    Ok(env.get_string(&JString::from(text))?.into())
}

/// An AES key in the Android Keystore. It never leaves it: the system encrypts for the app. The
/// key asks for no finger, so that the app can connect again by itself. An answer to an approval
/// asks for one ([`ScreenLock`]).
#[derive(Debug)]
struct Keystore;

const STORE: &str = "AndroidKeyStore";
const KEY: &str = "zycode";
const CIPHER: &str = "AES/GCM/NoPadding";
/// `KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT`.
const PURPOSES: i32 = 1 | 2;
/// `Cipher.ENCRYPT_MODE` and `Cipher.DECRYPT_MODE`.
const ENCRYPT: i32 = 1;
const DECRYPT: i32 = 2;
/// The nonce that the Keystore makes for GCM, in bytes, and the tag of GCM, in bits.
const NONCE: usize = 12;
const TAG: i32 = 128;

impl KeyVault for Keystore {
    /// The nonce, then what the cipher gives.
    fn seal(&self, secret: &[u8]) -> Result<Vec<u8>, String> {
        in_java("seal a key", |env| {
            let key = match kept_key(env)? {
                Some(key) => key,
                None => new_key(env)?,
            };
            let cipher = cipher(env)?;
            let key = [JValue::Int(ENCRYPT), JValue::Object(&key)];
            env.call_method(&cipher, "init", "(ILjava/security/Key;)V", &key)?;
            let nonce = env.call_method(&cipher, "getIV", "()[B", &[])?.l()?;
            let mut sealed = env.convert_byte_array(JByteArray::from(nonce))?;
            sealed.extend(run(env, &cipher, secret)?);
            Ok(sealed)
        })
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
        let gone = || "the key of this phone is not there any more".to_owned();
        let (nonce, sealed) = sealed.split_at_checked(NONCE).ok_or_else(gone)?;
        let opened = in_java("open a key", |env| {
            let Some(key) = kept_key(env)? else {
                return Ok(None);
            };
            let nonce = env.byte_array_from_slice(nonce)?;
            let nonce = env.new_object(
                "javax/crypto/spec/GCMParameterSpec",
                "(I[B)V",
                &[JValue::Int(TAG), JValue::Object(&nonce)],
            )?;
            let cipher = cipher(env)?;
            env.call_method(
                &cipher,
                "init",
                "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
                &[
                    JValue::Int(DECRYPT),
                    JValue::Object(&key),
                    JValue::Object(&nonce),
                ],
            )?;
            run(env, &cipher, sealed).map(Some)
        });
        opened?.ok_or_else(gone)
    }
}

fn cipher<'a>(env: &mut JNIEnv<'a>) -> JniResult<JObject<'a>> {
    let name = env.new_string(CIPHER)?;
    let made = env.call_static_method(
        "javax/crypto/Cipher",
        "getInstance",
        "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
        &[JValue::Object(&name)],
    );
    made?.l()
}

fn run(env: &mut JNIEnv<'_>, cipher: &JObject<'_>, bytes: &[u8]) -> JniResult<Vec<u8>> {
    let bytes = env.byte_array_from_slice(bytes)?;
    let done = env.call_method(cipher, "doFinal", "([B)[B", &[JValue::Object(&bytes)])?;
    env.convert_byte_array(JByteArray::from(done.l()?))
}

fn kept_key<'a>(env: &mut JNIEnv<'a>) -> JniResult<Option<JObject<'a>>> {
    let (name, alias) = (env.new_string(STORE)?, env.new_string(KEY)?);
    let nothing = JObject::null();
    let store = env.call_static_method(
        "java/security/KeyStore",
        "getInstance",
        "(Ljava/lang/String;)Ljava/security/KeyStore;",
        &[JValue::Object(&name)],
    );
    let store = store?.l()?;
    env.call_method(
        &store,
        "load",
        "(Ljava/security/KeyStore$LoadStoreParameter;)V",
        &[JValue::Object(&nothing)],
    )?;
    let key = env.call_method(
        &store,
        "getKey",
        "(Ljava/lang/String;[C)Ljava/security/Key;",
        &[JValue::Object(&alias), JValue::Object(&nothing)],
    );
    let key = key?.l()?;
    Ok((!key.is_null()).then_some(key))
}

fn new_key<'a>(env: &mut JNIEnv<'a>) -> JniResult<JObject<'a>> {
    let alias = env.new_string(KEY)?;
    let wanted = env.new_object(
        "android/security/keystore/KeyGenParameterSpec$Builder",
        "(Ljava/lang/String;I)V",
        &[JValue::Object(&alias), JValue::Int(PURPOSES)],
    )?;
    for (set, value) in [
        ("setBlockModes", "GCM"),
        ("setEncryptionPaddings", "NoPadding"),
    ] {
        let value = env.new_string(value)?;
        let values = env.new_object_array(1, "java/lang/String", value)?;
        env.call_method(
            &wanted,
            set,
            "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
            &[JValue::Object(&values)],
        )?;
    }
    let wanted = env.call_method(
        &wanted,
        "build",
        "()Landroid/security/keystore/KeyGenParameterSpec;",
        &[],
    );
    let wanted = wanted?.l()?;
    let (kind, store) = (env.new_string("AES")?, env.new_string(STORE)?);
    let maker = env.call_static_method(
        "javax/crypto/KeyGenerator",
        "getInstance",
        "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
        &[JValue::Object(&kind), JValue::Object(&store)],
    );
    let maker = maker?.l()?;
    env.call_method(
        &maker,
        "init",
        "(Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[JValue::Object(&wanted)],
    )?;
    env.call_method(&maker, "generateKey", "()Ljavax/crypto/SecretKey;", &[])?
        .l()
}

/// The screen of the system that unlocks the phone. It takes the finger or the face, and the code
/// of the screen lock.
#[derive(Debug)]
struct ScreenLock;

type Answer = Pin<Box<dyn Future<Output = Result<ActivityResult, ActivityError>> + Send>>;

impl Owner for ScreenLock {
    fn confirm(&self, title: &str, text: &str) -> Asking {
        let started = in_java("ask for the screen lock", |env| {
            let name = env.new_string("keyguard")?;
            let guard = env.call_method(
                context(),
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&name)],
            );
            let guard = guard?.l()?;
            let (title, text) = (env.new_string(title)?, env.new_string(text)?);
            // Null: the phone has no screen lock. The newer `BiometricPrompt` needs classes of
            // our own in Java; this screen of the system uses it by itself.
            let screen = env.call_method(
                &guard,
                "createConfirmDeviceCredentialIntent",
                "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/Intent;",
                &[JValue::Object(&title), JValue::Object(&text)],
            );
            let screen = screen?.l()?;
            if screen.is_null() {
                return Ok(None);
            }
            let answer: Answer = Box::pin(activity::start_for_result(env, &screen));
            Ok(Some(answer))
        });
        Box::pin(async move {
            let started = started.map_err(NotConfirmed::Failed)?;
            match started.ok_or(NotConfirmed::NoScreenLock)?.await {
                Ok(answer) if answer.code == RESULT_OK => Ok(()),
                Ok(_) => Err(NotConfirmed::Cancelled),
                Err(error) => Err(NotConfirmed::Failed(error.to_string())),
            }
        })
    }
}
