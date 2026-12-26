# Подключение Firebase (утренняя инструкция на 3 минуты)

Весь код авторизации (только через Google), движок синхронизации, правила безопасности `firestore.rules` и виджет аккаунта уже готовы. Чтобы включить облачную синхронизацию между ПК и будущим Android-приложением:

1. **Создай проект в Firebase Console:**
   - Перейди на https://console.firebase.google.com/ → **Add project** (например, `yoump3-sync`).
   - Отключи Google Analytics, если не нужен → создай проект.

2. **Включи вход через Google:**
   - **Build → Authentication → Get started → Sign-in method → Google → Enable → Save**.
   - Убедись, что `localhost` есть в **Authentication → Settings → Authorized domains** (обычно добавлен по умолчанию).

3. **Создай базу Firestore и загрузи правила:**
   - **Build → Firestore Database → Create database → Production mode** (выбери ближайший регион).
   - Открой вкладку **Rules**, скопируй содержимое файла [firestore.rules](../firestore.rules) из корня репозитория и нажми **Publish**.

4. **Подключи виджет в YouMP3:**
   - В Firebase Console: **Project settings (шестерёнка) → Your apps → Web (`</>`)** → зарегистрируй веб-приложение.
   - Скопируй весь блок `const firebaseConfig = { ... };` (или JSON).
   - В YouMP3 нажми на виджет **«Войти через Google»** → **«Подключить Firebase»** → вставь конфиг и сохрани.
   - Нажми **«Войти через Google»** — откроется системный браузер, после входа синхронизация запустится автоматически.

> Конфиг сохраняется локально в `downloads/firebase-config.json` (не коммитится в Git).
